/* vita-elf-create appends the module's SCE data after the end of the code segment and fails
   ("segment 1 overlaps") when the data segment starts less than ~3.5 KiB after it. Start the
   data segment at least one page past the end of the code instead. */
SECTIONS
{
  . = ALIGN(0x1000) + 0x1000;
}
INSERT AFTER .eh_frame;
