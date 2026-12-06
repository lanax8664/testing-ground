#!/usr/bin/perl
# repl_at.pl FILE 'anchor-regex' NEWCODE : replace the fn whose signature line matches anchor (with preceding /// and #[..] lines) by NEWCODE
use strict; my ($file, $anchor, $new) = @ARGV;
open my $f, '<', $file or die; my @l = <$f>; close $f;
open my $n, '<', $new or die; local $/; my $code = <$n>; close $n; $/ = "\n";
my @hits = grep { $l[$_] =~ /$anchor/ } 0..$#l; die "anchor matches ".scalar(@hits)." lines\n" unless @hits == 1;
my $s = $hits[0]; my $start = $s; $start-- while $start > 0 && $l[$start-1] =~ /^\s*(\/\/\/|#\[)/;
my $depth = 0; my $seen = 0; my $e = $s;
for my $i ($s..$#l) { my $t = $l[$i]; $t =~ s/\/\/.*$//; $t =~ s/"(?:\\.|[^"\\])*"//g; $t =~ s/'(?:\\.|[^'\\])'//g;
  for my $c (split //, $t) { if ($c eq '{') { $depth++; $seen = 1 } elsif ($c eq '}') { $depth-- } }
  if ($seen && $depth == 0) { $e = $i; last } }
$code .= "\n" unless $code =~ /\n$/;
splice @l, $start, $e - $start + 1, $code; open my $o, '>', $file or die; print $o @l; close $o;
print "replaced lines ", $start+1, "-", $e+1, "\n";
