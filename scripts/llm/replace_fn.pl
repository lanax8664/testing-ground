#!/usr/bin/perl
# replace_fn.pl <file.rs> <fn_name> <new_code.rs> [--add-after <fn_name>]
# c-322: swap a complete Rust function (doc comments + attributes + body) for a helper's
# complete-function answer. With --add-after, insert the new code after that function instead.
# Brace matching skips strings, chars and comments (good enough for our code style).
use strict; use warnings;
my ($file, $name, $new, $mode, $anchor) = @ARGV;
die "usage: replace_fn.pl file fn new.rs [--add-after fn]\n" unless $new;
open my $fh, '<', $file or die "$file: $!"; my $src = do { local $/; <$fh> }; close $fh;
open my $nh, '<', $new or die "$new: $!"; my $code = do { local $/; <$nh> }; close $nh;
$code =~ s/\s+\z/\n/;
sub span {
  my ($src, $name) = @_;
  my @hits;
  while ($src =~ /^[ \t]*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+|async\s+|unsafe\s+)*fn\s+\Q$name\E\b/mg) { push @hits, $-[0]; }
  die "fn $name: found ".scalar(@hits)." times\n" unless @hits == 1;
  my $start = $hits[0];
  # walk back over doc comments / attributes directly above
  while (1) {
    my $before = substr($src, 0, $start);
    last unless $before =~ /(^[ \t]*(?:\/\/\/[^\n]*|#\[[^\n]*\]|\/\/[^\n]*)\n)\z/m;
    $start -= length($1);
  }
  my $i = index($src, '{', $hits[0]); die "no body\n" if $i < 0;
  my ($depth, $n) = (0, length $src);
  for (; $i < $n; $i++) {
    my $c = substr($src, $i, 1);
    if ($c eq '"') { $i++; while ($i < $n && substr($src,$i,1) ne '"') { $i++ if substr($src,$i,1) eq '\\'; $i++; } next; }
    if ($c eq "'" && substr($src,$i,4) =~ /^'(\\.|[^\\'])'/) { $i += length($&) - 1; next; }
    if (substr($src,$i,2) eq '//') { $i = index($src, "\n", $i); next; }
    if (substr($src,$i,2) eq '/*') { $i = index($src, '*/', $i) + 1; next; }
    $depth++ if $c eq '{';
    if ($c eq '}') { $depth--; if ($depth == 0) { my $end = $i + 1; $end++ if substr($src,$end,1) eq "\n"; return ($start, $end); } }
  }
  die "fn $name: unbalanced\n";
}
if (($mode // '') eq '--add-after') {
  my (undef, $end) = span($src, $anchor);
  substr($src, $end, 0) = "\n" . $code;
} else {
  my ($s, $e) = span($src, $name);
  substr($src, $s, $e - $s) = $code;
}
open $fh, '>', $file or die; print $fh $src; close $fh;
print "ok: $name in $file\n";
