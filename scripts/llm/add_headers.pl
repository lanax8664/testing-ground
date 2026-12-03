# add_headers.pl <answer>: print the answer with "diff/---/+++" headers injected into every ```diff block
# that has none, using the last `path.rs` seen in a heading above it (c-247: answers that name files only in headings).
my $p = ''; my $in = 0; my $need = 0; my @buf;
while (my $l = <>) {
  if (!$in && $l =~ /^#{1,4}\s.*`([^`]+\.(?:rs|toml))`/) { $p = $1; $p = "fnv-vita/$p" unless $p =~ m{^fnv-vita/}; }
  if (!$in && $l =~ /^```diff/) { $in = 1; @buf = ($l); next; }
  if ($in) {
    if ($l =~ /^```\s*$/) {
      my $has = grep { /^\+\+\+ / } @buf;
      print $buf[0]; print "diff --git a/$p b/$p\n--- a/$p\n+++ b/$p\n" if !$has && $p; print @buf[1..$#buf]; print $l; $in = 0; next;
    }
    next if @buf == 1 && $l =~ /^\s*$/; # c-251: blank line after the fence
    push @buf, $l; next;
  }
  print $l;
}
