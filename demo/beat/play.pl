#!/usr/bin/env perl
# Time a local DecFit game. No server credentials go to the browser or replay file.
use strict;
use warnings;
use FindBin;
use IPC::Open2;
use JSON::PP qw(encode_json decode_json);
use Time::HiRes qw(clock_gettime CLOCK_MONOTONIC);
use File::Temp qw(tempfile);

my ($cli, $port) = @ARGV;
die "Usage: perl play.pl /path/to/decfit [port]\n" unless $cli;
$port //= 11436;
open my $source, '<', "$FindBin::Bin/chart.js" or die "Cannot read chart.js: $!\n";
my $json = do { local $/; <$source> };
$json =~ s/^const chart = //;
$json =~ s/;\s*$//;
my $chart = decode_json($json);
my @grid = split //, join '', @{$chart->{steps}};
my $tick = 60000 / $chart->{bpm} / 4;
my %state = (L => 'Red note', R => 'Blue note', x => 'Bomb', X => 'Bomb', '.' => 'Empty');

sub ask {
    my ($cue) = @_;
    my $pid = open2(my $out, my $in, $cli, '--model', $chart->{model},
                    '--port', $port, 'request', '--stdin');
    print $in encode_json({state => $cue, questions => {action => $chart->{question}}});
    close $in;
    my $response = do { local $/; <$out> };
    close $out;
    waitpid $pid, 0;
    die "Request failed. Check the Coba service and port.\n" if $?;
    my $reply = decode_json($response);
    my $action = $reply->{answers}{action}{choice};
    die "Invalid Coba response.\n" unless $reply->{model} eq $chart->{model}
        && exists $chart->{question}{criteria}{$action};
    return $action;
}

ask('Empty');
print "Playing 128 BPM on the local Coba service...\n";
my $start = clock_gettime(CLOCK_MONOTONIC);
sub elapsed { return (clock_gettime(CLOCK_MONOTONIC) - $start) * 1000; }
my @moves;
my $calls = 0;
while ((my $t = elapsed()) < 14000) {
    my $i = int(($t + 64) / $tick);
    my $cue = $t <= $i * $tick + 48 ? $state{$grid[$i]} : 'Empty';
    my $key = ask($cue);
    my $end = elapsed();
    $calls++;
    die "A request exceeded the end of the track.\n" if $end > 15000;
    push @moves, [$end, $key, $end - $t] if $key ne 'wait' || $cue ne 'Empty';
    # A hit consumes the closest matching note, including a possible early hit.
    next if $key eq 'wait';
    my %targets = $key eq 'left' ? (L => 1, x => 1) : (R => 1, X => 1);
    my $j = int($end / $tick + 0.5);
    for my $k ($j, $j - 1, $j + 1) {
        next if $k < 0 || abs($end - $k * $tick) > 73 || !$targets{$grid[$k]};
        $grid[$k] = '.';
        last;
    }
}
my ($file,$name) = tempfile('beat-XXXXXXXX', SUFFIX => '.json', DIR => '.');
print $file encode_json({format=>'decfit-beat/1', model=>$chart->{model}, calls=>$calls, moves=>\@moves});
close $file or die "Cannot write replay: $!\n";
print "$calls calls. Open index.html and load $name\n";
