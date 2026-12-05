#!/usr/bin/env bash
# xml_outline.sh <menu.xml> — structure-only outline of an original menu XML for helper requests (c-291):
# tile elements with their name and <id>, plus the trait element names each tile carries (user*, _*, ...).
# No values, no strings: game text never leaves the machine.
set -eu
perl -0777 -ne '
  s/<!--.*?-->//gs;
  my @tiles = qw(menu rect image text nif hotrect radialtile template window);
  my %tile = map { $_ => 1 } @tiles; my $depth = 0; my @traits; my $open = "";
  while (/<(\/?)([A-Za-z_][\w]*)([^>]*?)(\/?)>/g) {
    my ($close, $tag, $attr, $self) = ($1, lc $2, $3, $4);
    if ($tile{$tag}) {
      if ($close) { $depth--; next; }
      my ($name) = $attr =~ /name="([^"]*)"/; $name //= "";
      my $id = ""; my $rest = substr($_, pos($_), 400);
      if ($rest =~ /^\s*(?:<[^>]*>\s*)*?<id>\s*([^<]*?)\s*<\/id>/s) { $id = " id=$1"; }
      print "  " x $depth, "<$tag name=\"$name\"$id>\n"; $depth++ unless $self;
    } elsif (!$close && $tag =~ /^(user\d+|_[\w]+|id|visible|x|y|width|height|string|filename|font|justify|wrapwidth|depth|alpha|zoom|target|clicksound|xbuttona|xbuttonb)$/) {
      print "  " x $depth, ". $tag\n";
    }
  }' "$1" | awk '/</{tile=$0; delete seen} !(/^ *\. / && seen[tile $0]++)'
