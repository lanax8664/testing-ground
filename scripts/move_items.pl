#!/usr/bin/perl
# move_items.pl <src.rs> <new_module_name> <item_start_line>... (c-267, cleanup pass)
# Moves the given top-level items (each with its preceding ///, //, #[...] lines) from src.rs into
# <dir>/<new_module_name>.rs, which starts with `use super::*;`. Moved top-level items, struct fields,
# impl methods and extern-block fns become pub(crate). src.rs gets `mod name; use name::*;` after the
# last `mod` line. The end of an item is the line before the next top-level item (or its doc/attrs).
use strict; use warnings;
my ($src, $name, @starts) = @ARGV;
open my $h, '<', $src or die "$src: $!"; my @l = <$h>; close $h;
my $top = qr/^(pub(\(crate\))? )?(fn|struct|enum|impl|mod|const|static|type|trait|extern|unsafe|#\[cfg\(test\)\])\b/;
my @tops; for my $i (0..$#l) { push @tops, $i if $l[$i] =~ $top; }
sub ext_start { my $i = shift; $i-- while $i > 0 && $l[$i-1] =~ /^(\/\/|#\[)/; return $i; }
my %take;
for my $s (@starts) {
  my $i = $s - 1; die "line $s is not a top-level item: $l[$i]" unless $l[$i] =~ $top;
  my ($next) = grep { $_ > $i } @tops;
  # an attribute line like #[cfg(test)] counts as top-level: skip it as "next" when it belongs to this item
  my $end = defined $next ? ext_start($next) - 1 : $#l;
  $end = $i if $end < $i;
  $take{$_} = 1 for ext_start($i)..$end;
}
my (@keep, @moved); for my $i (0..$#l) { if ($take{$i}) { push @moved, $l[$i] } else { push @keep, $l[$i] } }
# visibility: top-level items, struct fields, impl methods, extern fns
my ($in_struct, $in_extern, $in_impl, $depth) = (0, 0, 0, 0);
for (@moved) {
  if ($depth == 0) {
    $in_struct = /^(pub(\(crate\))? )?struct\b.*\{\s*$/ ? 1 : 0;
    $in_extern = /^(unsafe )?extern "C"\s*\{/ ? 1 : 0;
    $in_impl = /^impl\b(?!.* for )/ ? 1 : 0;
    s/^(fn|struct|enum|const|static|type|trait)\b/pub(crate) $1/;
    s/^(struct \w+\s*\{\s*)([a-z_]\w*:)/$1pub(crate) $2/;   # one-line struct: first field
  } elsif ($depth == 1) {
    s/^(\s+)([a-z_]\w*\s*:)/$1pub(crate) $2/ if $in_struct;
    s/^(\s+)(fn\b)/$1pub(crate) $2/ if $in_extern || $in_impl;
  }
  my $o = () = /\{/g; my $c = () = /\}/g; $depth += $o - $c; $depth = 0 if $depth < 0;
}
s/(struct \w+ \{ )(.*)( \})/$1 . join(", ", map { s{^\s*(?!pub)}{pub(crate) }r } split(m{, }, $2)) . $3/e for @moved; # one-line structs
(my $dir = $src) =~ s{/[^/]+$}{};
open my $o, '>', "$dir/$name.rs" or die; print $o "//! c-267: moved from main.rs in the cleanup pass (no behaviour change).\n#![allow(unused_imports)]\nuse super::*;\n\n", @moved; close $o;
my $last_mod = 0; for my $i (0..$#keep) { $last_mod = $i if $keep[$i] =~ /^mod \w+;/; }
splice @keep, $last_mod + 1, 0, "mod $name; use ${name}::*; // c-267 cleanup\n";
open $o, '>', $src or die; print $o @keep; close $o;
printf "moved %d lines into %s.rs\n", scalar(@moved), $name;
