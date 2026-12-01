# xmlpick.pl file name... : print each element whose name="X" (tag-balanced, first match per name)
my ($f, @names) = @ARGV; local $/; open my $h, '<', $f or die; my $s = <$h>;
for my $n (@names) {
  if ($s =~ /(<(\w+)\b[^>]*\bname\s*=\s*"\Q$n\E"[^>]*>)/si) { my $tag = $2; my $start = $-[0]; my $pos = $+[0]; my $depth = 1;
    while ($depth > 0 && $s =~ /<(\/?)\Q$tag\E\b[^>]*?(\/?)>/gsi) { } # placeholder
    pos($s) = $pos; $depth = 1;
    while ($depth > 0 && $s =~ /<(\/?)\Q$tag\E\b[^>]*?(\/?)>/gsi) { if ($1) { $depth-- } elsif (!$2) { $depth++ } }
    print "<!-- $n -->\n", substr($s, $start, pos($s) - $start), "\n\n"; } else { print "<!-- $n: NOT FOUND -->\n\n" } }
