$apiKey = & '{{CLI}}' --cache-dir '{{CACHE}}' --port {{PORT}} api-key
if ($LASTEXITCODE -ne 0) { throw 'Local API identity verification failed' }
$uri = [Uri]'{{URL}}'
if ($uri.Scheme -ne 'https' -or $uri.Host -ne '127.0.0.1' -or $uri.Port -ne {{PORT}} -or $uri.UserInfo -or $uri.Fragment) {
    throw 'Generated API request must target the verified IPv4 loopback service'
}
$json = @'
{{REQUEST}}
'@
$body = [Text.Encoding]::UTF8.GetBytes($json)
Add-Type -AssemblyName System.Net.Http
$pem = (& '{{CLI}}' --cache-dir '{{CACHE}}' --port {{PORT}} api-certificate --pem) -join "`n"
if ($LASTEXITCODE -ne 0) { throw 'Managed HTTPS certificate is unavailable' }
$der = [Convert]::FromBase64String(($pem -replace '-----BEGIN CERTIFICATE-----|-----END CERTIFICATE-----|\s', ''))
# Build a CLR expression delegate. This loads no external compiler or tools.
$expected = [Security.Cryptography.X509Certificates.X509Certificate2]::new($der)
$expectedHex = $expected.GetRawCertDataString()
$expected.Dispose()
$expression = [Linq.Expressions.Expression]
$certificateType = [Security.Cryptography.X509Certificates.X509Certificate2]
$requestParameter = $expression::Parameter([Net.Http.HttpRequestMessage], 'request')
$certificateParameter = $expression::Parameter($certificateType, 'certificate')
$chainParameter = $expression::Parameter([Security.Cryptography.X509Certificates.X509Chain], 'chain')
$errorsParameter = $expression::Parameter([Net.Security.SslPolicyErrors], 'errors')
$now = $expression::Property($null, [DateTime].GetProperty('Now'))
$checks = @(
    $expression::NotEqual($certificateParameter, $expression::Constant($null, $certificateType)),
    $expression::Equal($expression::Call($certificateParameter, $certificateType.GetMethod('GetRawCertDataString', [Type[]]@())), $expression::Constant($expectedHex)),
    $expression::Equal($expression::And($expression::Convert($errorsParameter, [int]), $expression::Constant(-5)), $expression::Constant(0)),
    $expression::LessThanOrEqual($expression::Property($certificateParameter, 'NotBefore'), $now),
    $expression::GreaterThanOrEqual($expression::Property($certificateParameter, 'NotAfter'), $now)
)
$bodyCheck = $checks[0]
for ($i = 1; $i -lt $checks.Length; $i++) { $bodyCheck = $expression::AndAlso($bodyCheck, $checks[$i]) }
$delegateType = [Func[Net.Http.HttpRequestMessage, Security.Cryptography.X509Certificates.X509Certificate2, Security.Cryptography.X509Certificates.X509Chain, Net.Security.SslPolicyErrors, bool]]
$parameters = [Linq.Expressions.ParameterExpression[]]@($requestParameter, $certificateParameter, $chainParameter, $errorsParameter)
$validator = $expression::Lambda($delegateType, $bodyCheck, $parameters).Compile()
$handler = [Net.Http.HttpClientHandler]::new()
$handler.ServerCertificateCustomValidationCallback = $validator
$handler.UseProxy = $false
$handler.AllowAutoRedirect = $false
$handler.UseCookies = $false
$client = [Net.Http.HttpClient]::new($handler)
$client.Timeout = [Threading.Timeout]::InfiniteTimeSpan
$clock = [Diagnostics.Stopwatch]::StartNew()
try {
    for ($attempt = 0; $attempt -le 3; $attempt++) {
        $remaining = 600 - $clock.Elapsed.TotalSeconds
        if ($remaining -lt 1) { throw 'DecFit request time limit reached' }
        $request = [Net.Http.HttpRequestMessage]::new([Net.Http.HttpMethod]::Post, $uri)
        $request.Headers.Add('Authorization', 'Bearer ' + ([string]$apiKey).Trim())
        $request.Content = [Net.Http.ByteArrayContent]::new($body)
        $request.Content.Headers.ContentType = [Net.Http.Headers.MediaTypeHeaderValue]::Parse('application/json; charset=utf-8')
        $cancel = [Threading.CancellationTokenSource]::new()
        $cancel.CancelAfter([TimeSpan]::FromSeconds([Math]::Min(180, $remaining)))
        $response = $null
        $status = 0
        $delay = 1.0
        $stopRetry = $false
        try {
            $response = $client.SendAsync($request, $cancel.Token).GetAwaiter().GetResult()
            $status = [int]$response.StatusCode
            $text = $response.Content.ReadAsStringAsync().GetAwaiter().GetResult()
            $value = $null
            try { $value = $text | ConvertFrom-Json -ErrorAction Stop } catch { }
            if ($response.IsSuccessStatusCode) {
                if ($null -eq $value) { throw 'DecFit returned invalid JSON' }
                Write-Output $value
                break
            }
            if ($null -ne $value -and $null -ne $value.diagnostic -and
                $value.diagnostic.retryable -is [bool] -and -not $value.diagnostic.retryable) {
                $stopRetry = $true
                throw ("DecFit {0}: {1}" -f $value.diagnostic.code, $value.diagnostic.next_action)
            }
            $retry = $response.Headers.RetryAfter
            if ($null -ne $retry) {
                if ($null -ne $retry.Delta) { $delay = [Math]::Max(0, $retry.Delta.TotalSeconds) }
                elseif ($null -ne $retry.Date) { $delay = [Math]::Max(0, ($retry.Date - [DateTimeOffset]::UtcNow).TotalSeconds) }
            }
            throw ("DecFit HTTP {0}; no redirect was followed" -f $status)
        } catch {
            if ($stopRetry -or $attempt -eq 3 -or $status -notin @(0, 408, 429, 500, 502, 503, 504) -or ($clock.Elapsed.TotalSeconds + $delay) -ge 600) { throw }
            Start-Sleep -Milliseconds ([int][Math]::Ceiling($delay * 1000))
        } finally {
            if ($null -ne $response) { $response.Dispose() }
            $cancel.Dispose()
            $request.Dispose()
        }
    }
} finally {
    $client.Dispose()
    $apiKey = $null
}
