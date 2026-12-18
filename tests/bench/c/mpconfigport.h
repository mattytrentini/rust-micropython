#include <alloca.h>
#include <stdint.h>

#define MICROPY_CONFIG_ROM_LEVEL        (MICROPY_CONFIG_ROM_LEVEL_MINIMUM)
#define MICROPY_ENABLE_COMPILER         (0)
#define MICROPY_ENABLE_GC               (1)
#define MICROPY_PERSISTENT_CODE_LOAD    (1)
#define MICROPY_ENABLE_EXTERNAL_IMPORT  (1)
#define MICROPY_HAS_FILE_READER         (1)
#define MICROPY_ERROR_REPORTING         (MICROPY_ERROR_REPORTING_NONE)
#define MICROPY_PY_SYS                  (0)

// Upstream guards zero-copy .mpy loading with MICROPY_VFS_ROM. Enable that
// loader path, but do not include VFS code or attempt to mount ROMFS.
#define MICROPY_VFS                     (0)
#define MICROPY_VFS_ROM                 (1)
#define MICROPY_VFS_ROM_IOCTL           (0)

typedef long mp_off_t;
