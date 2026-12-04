# add_headers.pl <answer>: print the answer with "diff/---/+++" headers injected into every ```diff block
# that has none, using the last `path.rs` seen in a heading above it (c-247: answers that name files only in headings).
# c-255: unclosed ```diff blocks (A6) are flushed at the next ```diff or at end of file instead of being dropped;
# a blank line right after the fence is skipped (c-251).
my $p = ''; my $in = 0; my @buf;
sub flush {
  return unless $in;
  my $has = grep { /^\+\+\+ / } @buf;
  print $buf[0];
  print "diff --git a/$p b/$p\n--- a/$p\n+++ b/$p\n" if !$has && $p;
  print @buf[1..$#buf];
  print "```\n";
  $in = 0; @buf = ();
}
while (my $l = <>) {
  if (!$in && $l =~ /^#{1,4}\s.*`([^`]+\.(?:rs|toml))`/) { $p = $1; $p = "fnv-vita/$p" unless $p =~ m{^fnv-vita/}; }
  if ($l =~ /^```diff/) { flush(); $in = 1; @buf = ($l); next; }
  # c-264: an unfenced unified diff ("--- a/…" outside any fence) becomes its own block
  if (!$in && $l =~ m{^--- (a/|/dev/null)}) { $in = 2; @buf = ("```diff\n", $l); next; }
  if ($in == 2 && $l !~ /^([ +\-@\\]|diff |index |new file|deleted file)/ && $l !~ /^\s*$/) { flush(); print $l; next; }
  if ($in) {
    if ($l =~ /^```\s*$/) { flush(); next; }
    next if @buf == 1 && $l =~ /^\s*$/;
    push @buf, $l; next;
  }
  print $l;
}
flush();
