ENTRY(__ram_header)

MEMORY
{
    IMAGE (rwx) : ORIGIN = RAM_BASE, LENGTH = 0x20020000 - RAM_BASE
}

SECTIONS
{
    .probe_header : {
        __ram_header = .;
        KEEP(*(.rodata.*RAM_ENTRY* .data.rel.ro.*RAM_ENTRY*));
    } > IMAGE
    .text : { *(.text .text.*); } > IMAGE
    .rodata : { *(.rodata .rodata.*); } > IMAGE
    .data : { *(.data .data.*); } > IMAGE
    .bss (NOLOAD) : { *(.bss .bss.*); } > IMAGE
    __ram_image_size = ABSOLUTE(. - ORIGIN(IMAGE));
    /DISCARD/ : { *(.ARM.exidx* .ARM.extab* .eh_frame*); }
}

ASSERT(ADDR(.probe_header) == ORIGIN(IMAGE) && SIZEOF(.probe_header) == 4, "RAM probe needs one entry pointer")
ASSERT(RAM_BASE < 0x20020000 && __ram_image_size <= LENGTH(IMAGE), "RAM probe image exceeds SRAM")
