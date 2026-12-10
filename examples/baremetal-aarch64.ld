ENTRY(_start)

SECTIONS
{
  . = 0x40000000;

  .text : {
    KEEP(*(.text*))
  }

  .rodata : {
    *(.rodata*)
    *(.eh_frame*)
  }

  .data : {
    *(.data*)
  }

  .bss : {
    *(.bss*)
    *(COMMON)
  }

  /DISCARD/ : {
    *(.comment)
    *(.note*)
  }
}
