#include <string.h>

#include "py/builtin.h"
#include "py/cstack.h"
#include "py/gc.h"
#include "py/mperrno.h"
#include "py/persistentcode.h"
#include "py/reader.h"
#include "py/runtime.h"
#include "shared/runtime/gchelper.h"

#define HEAP_BYTES (8 * 1024)
#define GC_BLOCK_BYTES (MICROPY_BYTES_PER_GC_BLOCK)

// The emulator patches this word in the flash load image before Reset_Handler
// copies .data. Keep the full backing reservation identical at every limit.
volatile uint32_t benchmark_heap_bytes __attribute__((used)) = HEAP_BYTES;
static uint8_t heap[HEAP_BYTES] __attribute__((aligned(GC_BLOCK_BYTES)));
extern uint8_t _estack[];

typedef struct {
    const char *path;
    const uint8_t *data; // NULL for a directory
    size_t len;
} rom_file_t;

#include "benchmark_mpy.h"

static const rom_file_t *find_file(const char *path) {
    for (const rom_file_t *file = rom_files; file->path; ++file) {
        if (strcmp(path, file->path) == 0) {
            return file;
        }
    }
    return NULL;
}

mp_import_stat_t mp_import_stat(const char *path) {
    const rom_file_t *file = find_file(path);
    if (file == NULL) {
        return MP_IMPORT_STAT_NO_EXIST;
    }
    return file->data ? MP_IMPORT_STAT_FILE : MP_IMPORT_STAT_DIR;
}

void mp_reader_new_file(mp_reader_t *reader, qstr filename) {
    const rom_file_t *file = find_file(qstr_str(filename));
    if (file == NULL || file->data == NULL) {
        mp_raise_OSError(MP_ENOENT);
    }
    mp_reader_new_mem(reader, file->data, file->len, MP_READER_IS_ROM);
}

void gc_collect(void) {
    gc_collect_start();
    gc_helper_collect_regs_and_stack();
    gc_collect_end();
}

static MP_NORETURN void fatal(void) {
    // A fatal error is not a normal WFI completion, even if Python printed
    // all the expected output before reaching it.
    __asm volatile ("bkpt #0");
    for (;;) {
    }
}

void nlr_jump_fail(void *value) {
    (void)value;
    fatal();
}

void __fatal_error(const char *message) {
    (void)message;
    fatal();
}

MP_NORETURN void bare_main(void) {
    const uint32_t heap_bytes = benchmark_heap_bytes;
    if (heap_bytes < 256 || heap_bytes > sizeof(heap) || heap_bytes % GC_BLOCK_BYTES) {
        fatal();
    }
    mp_cstack_init_with_top(_estack, 0); // the minimum ROM level does not check stack limits
    gc_init(heap, heap + heap_bytes);

    nlr_buf_t nlr;
    if (nlr_push(&nlr) == 0) {
        mp_init();
        mp_compiled_module_t code;
        code.context = m_new_obj(mp_module_context_t);
        code.context->module.globals = mp_globals_get();
        mp_reader_t reader;
        mp_reader_new_mem(&reader, benchmark_entry, sizeof(benchmark_entry), MP_READER_IS_ROM);
        mp_raw_code_load(&reader, &code);
        mp_call_function_0(mp_make_function_from_proto_fun(code.rc, code.context, NULL));
        nlr_pop();
        mp_deinit();
    } else {
        mp_obj_print_exception(&mp_plat_print, MP_OBJ_FROM_PTR(nlr.ret_val));
    }
    for (;;) {
        __asm volatile ("wfi");
    }
}
