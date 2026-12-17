# Windows complete-package authentication

[All docs](../README.md) · [简体中文](windows-package-authentication_cn.md)

The default installer uses the ordinary installation mode, which checks package consistency and records `local-consistency-only`. A matching file hash checks the bytes against the expected digest. The publisher mode described here adds verification with an independently trusted key. Use the selected entry and its acceptance results to determine which trust checks apply. [Distribution trust checks](../reference/security.md#publisher-authentication)

## Use a trusted entry point

Run a trusted installer to check a candidate package. Do not use a script from an untrusted candidate to establish its own trust. After installation, `decfit.ps1` calls the store's `trusted-manager.ps1`. The launcher checks that manager's stored hash. The manager checks the complete active generation before it returns an executable path. It does not execute the generation's `install_windows.ps1`.

For a publisher-authenticated store, use an independently authenticated public key and its independently confirmed SHA-256 fingerprint:

```powershell
& $trustedInstaller -PackageDirectory $candidate -InstallRoot $store `
  -RequireSigned -TrustedPublisherKey $publisherPublicKey `
  -TrustedPublisherKeySha256 $confirmedKeySha256
```

This uses Windows PowerShell 5.1 and Windows .NET cryptography. Users do not install Python, OpenSSL or build tools. A missing key, wrong fingerprint, absent signature or invalid signature fails before package files are copied or activated. No real publisher key is designated by this example.

The store keeps the complete public key and its fingerprint in its protected state. Updates, status, resolution and rollback use that policy even when later commands omit the signing flags or the original key file is no longer present. An existing publisher store rejects a different key and an unsigned package. `-RequireSigned:$false` cannot remove its saved policy. Upgrading a local store to publisher mode requires a correctly authenticated new package; an older unsigned generation then cannot pass rollback authentication.

`-PublisherThumbprint <certificate-thumbprint>` adds an EXE Authenticode check. It requires complete-package authentication as well. An EXE signature alone cannot authenticate adjacent scripts or DLLs. Check Windows signing when the selected entry requires it, and establish trust in the first installer download.

## Signature format

The complete payload list is `package-manifest.json`. Each entry has the file's size and SHA-256. It covers the EXE, manager script, both CRT copies, notices and other package files. `package-manifest.sig` is a detached RSA PKCS#1 v1.5 SHA-256 signature over the **exact manifest bytes**, including a BOM or final newline when present. The manifest and its signature are not entries in their own payload list.

The public key file is UTF-8 JSON with these fields:

```json
{
  "schema_version": 1,
  "algorithm": "rsa-pkcs1-sha256",
  "modulus": "<base64 unsigned RSA modulus>",
  "exponent": "AQAB"
}
```

The modulus must have 2048 to 8192 bits. The fingerprint is SHA-256 of the exact public key file bytes. A fingerprint supplied only by the candidate is not independent trust. Private keys never belong in a package or store.

The manager authenticates a bounded private snapshot of the manifest before JSON interpretation. It copies only the admitted file set, retains the authenticated manifest/signature bytes, and checks the destination against that same admission before activation. A candidate manifest changed after admission cannot replace the admitted bytes. Changed payload bytes fail the destination check.

The store has a protected user DACL. Existing ancestor directories must have trusted owners and must not let other principals delete, replace or take control of the store. Normal directory-creation permission alone is not treated as permission to delete an existing child. Use a dedicated user directory; shared or linked storage can fail this gate.

## Maintainer packaging and tests

`scripts/package_windows.ps1 -PublisherSignature <detached-signature>` includes a bounded signature sidecar after it writes the inner manifest. It records the sidecar's hash in the external package manifest. The supplied signature must correspond to the exact generated inner manifest. A two-pass packaging procedure must keep source, binary and package inputs identical. Inclusion and a matching hash do not verify a publisher; test the result with the trusted native manager and the independent key. The candidate remains unpublished until the other release gates pass.

`scripts/verify_release.py` authenticates the external archive manifest through an independent publisher key before package interpretation. That maintainer gate and the native Windows store gate protect different entry points. Neither replaces the other.

[Release testing](../maintainers/first-release-testing.md) describes the native package check. Publisher authentication and clean-host testing require separate evidence.
