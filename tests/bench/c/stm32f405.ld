ENTRY(Reset_Handler)

MEMORY
{
    VECTORS (rx) : ORIGIN = 0x08000000, LENGTH = 16K
    /* Preserve PyBoard's internal flash filesystem (sectors 1–4). */
    FLASH (rx)   : ORIGIN = 0x08020000, LENGTH = 896K
    RAM (rw)     : ORIGIN = 0x20000000, LENGTH = 128K
}

_estack = ORIGIN(RAM) + LENGTH(RAM);

SECTIONS
{
    .isr_vector : { KEEP(*(.isr_vector)) } > VECTORS

    .text :
    {
        *(.text .text.*)
        *(.rodata .rodata.*)
    } > FLASH

    .data : ALIGN(4)
    {
        _sdata = .;
        *(.data .data.*)
        _edata = .;
    } > RAM AT > FLASH
    _sidata = LOADADDR(.data);

    .bss (NOLOAD) : ALIGN(16)
    {
        _sbss = .;
        *(.bss .bss.* COMMON)
        _ebss = .;
    } > RAM
}
