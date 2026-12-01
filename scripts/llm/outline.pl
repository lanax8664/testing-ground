# structure-only outline of a Gamebryo menu XML: tile/template elements with name attributes, nested; user traits listed by name
local $/; my $x = <STDIN>; $x =~ s/<!--.*?-->//gs;
my $d = 0; my %tile = map { $_ => 1 } qw(menu rect image text nif template radial hotrect window include);
my @users;
while ($x =~ /<(\/?)([A-Za-z_][\w]*)([^>]*?)(\/?)>/g) {
  my ($close, $tag, $attr, $self) = ($1, lc $2, $3, $4);
  next unless $tile{$tag} || $tag =~ /^_?user\d+$|^_/;
  if ($tile{$tag}) {
    if ($close) { $d--; print "  " x $d, "</$tag>\n" if $tag eq 'template'; next }
    my ($n) = $attr =~ /name="([^"]*)"/; my ($s) = $attr =~ /src="([^"]*)"/;
    print "  " x $d, "<$tag", ($n ? " name=$n" : ""), ($s ? " src=$s" : ""), ">\n";
    $d++ unless $self;
  } elsif (!$close) { print "  " x $d, ".$tag\n" }
}
