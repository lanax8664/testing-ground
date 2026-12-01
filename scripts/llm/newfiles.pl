# create files that a unified diff adds from /dev/null (prep tool): prints the paths written
my ($patch, $root) = @ARGV; open my $f, '<', $patch or die; my ($path, $out, $new) = (undef, undef, 0); my $prev = '';
while (<$f>) {
  if (/^--- (\S+)/) { $new = ($1 eq '/dev/null'); next }
  if (/^\+\+\+ b\/(\S+)/) { close $out if $out; undef $out; if ($new) { ($path = $1) =~ s{^fnv-vita/}{}; open $out, '>', "$root/$path" or die "$root/$path: $!"; print "new $path\n" } next }
  next unless $out;
  if (/^diff --git/) { close $out; undef $out; next }
  next if /^@@/;
  print $out substr($_, 1) if /^\+/;
}
close $out if $out;
