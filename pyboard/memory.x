MEMORY
{
    FLASH (rx) : ORIGIN = 0x08000000, LENGTH = 1024K
    RAM (rwx)  : ORIGIN = 0x20000000, LENGTH = 128K
}

/* Match the stock non-Mboot layout: vectors in sector 0, code after /flash.
   Keep the ELF segments separate; do not program a flat binary across the gap. */
_stext = 0x08020000;
