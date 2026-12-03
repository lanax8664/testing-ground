# headed_files.pl <answer.md> <fnv-vita dir>: write whole files that an answer gives under a heading such as
#   "## Replace `crates/game/src/x.rs`", "## New file: `tools/fnv-bake/src/x.rs`", "### `crates/ui/src/x.rs` — new file"
# followed by a ```rust (or ```toml) block. Paths may omit the leading "fnv-vita/". Prints what it wrote. (c-237)
use strict; use warnings;
my ($answer, $root) = @ARGV; open my $h, '<', $answer or die "$answer: $!"; my @lines = <$h>; close $h;
for (my $i = 0; $i < @lines; $i++) {
  my $l = $lines[$i];
  next unless $l =~ /^#{2,4}\s.*`([^`]+\.(?:rs|toml|sh))`/; my $path = $1;
  next unless $l =~ /(replace|new file|— new|- new)/i; $path =~ s{^fnv-vita/}{};
  my $j = $i + 1; $j++ while $j < @lines && $lines[$j] !~ /^(`{3,})(rust|toml|bash|sh)\s*$/ && $lines[$j] !~ /^#{2,4}\s/;
  next unless $j < @lines && $lines[$j] =~ /^(`{3,})(rust|toml|bash|sh)/; my $fence = $1; # c-256: 4-backtick fences
  my @body; for (my $k = $j + 1; $k < @lines; $k++) { last if $lines[$k] =~ /^$fence\s*$/; push @body, $lines[$k]; }
  my $out = "$root/$path"; (my $dir = $out) =~ s{/[^/]+$}{}; system('mkdir', '-p', $dir);
  open my $o, '>', $out or die "$out: $!"; print $o @body; close $o; print "headed file $path (", scalar(@body), " lines)\n";
}
