# write every "New file: `path`" + following ```rust block to <root>/<path>  (prep tool)
my ($md, $root) = @ARGV; open my $f, '<', $md or die; my @l = <$f>; my $path; my $in = 0; my $out;
for (@l) {
  if (!$in && /(?i)\bnew\b(?:\s+file)?:?\s*`([^`]+\.rs)`/) { $path = $1; $path =~ s{^fnv-vita/}{}; next }
  if (!$in && defined $path && /^```rust/) { $in = 1; open $out, '>', "$root/$path" or die "$root/$path: $!"; next }
  if ($in && /^```\s*$/) { $in = 0; close $out; print "wrote $path\n"; undef $path; next }
  print $out $_ if $in;
}
