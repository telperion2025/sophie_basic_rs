ENTRY(Reset)

MEMORY
{
  FLASH (rx) : ORIGIN = 0x00000000, LENGTH = 16M
  RAM (rwx) : ORIGIN = 0x20000000, LENGTH = 4M
}

SECTIONS
{
  .vector_table : {
    KEEP(*(.vector_table))
  } > FLASH

  .text : {
    *(.text*)
  } > FLASH

  .rodata : {
    *(.rodata*)
    *(.eh_frame*)
  } > FLASH

  .data : {
    _sdata = .;
    *(.data*)
    _edata = .;
  } > RAM AT> FLASH

  .bss : {
    _sbss = .;
    *(.bss*)
    *(COMMON)
    _ebss = .;
  } > RAM

  _sidata = LOADADDR(.data);
  _stack_top = ORIGIN(RAM) + LENGTH(RAM);

  /DISCARD/ : {
    *(.comment)
    *(.note*)
    *(.ARM.exidx*)
    *(.ARM.extab*)
  }
}
