#!/usr/bin/env bash
# elf_gap_fix.sh (c-264): vita-elf-create needs ~3.5 KiB free after the text segment ("Cannot allocate N bytes for SCE
# data at end of segment 0; segment 1 overlaps"). Grow ELF_GAP_PAD in main.rs so the text segment ends just past a
# 4 KiB boundary (the data segment then moves up one page). Prints the new pad size. Run after a failed vita build.
set -eu; R=~/edits/projects/fo-nv-vita; M=$R/fnv-vita/apps/vita-house/src/main.rs
E=$R/fnv-vita/apps/vita-house/target/armv7-sony-vita-newlibeabihf/release/vita-house.elf
read -r vaddr filesz < <(readelf -lW "$E" | awk '/LOAD/ {print $3, $5; exit}')
end=$(( vaddr + filesz )); gap=$(( (0x1000 - (end & 0xfff)) & 0xfff ))
cur=$(grep -oE 'static ELF_GAP_PAD: \[u8; [0-9]+\]' "$M" | grep -oE '[0-9]+\]' | tr -d ']')
new=$(( cur + gap + 16 ))
sed -i "s/static ELF_GAP_PAD: \[u8; $cur\] = \[0; $cur\]/static ELF_GAP_PAD: [u8; $new] = [0; $new]/" "$M"
echo "ELF_GAP_PAD $cur -> $new (text end 0x$(printf %x $end), gap was $gap bytes)"
