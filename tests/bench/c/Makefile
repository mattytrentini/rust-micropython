include ../../py/mkenv.mk

# Build only the standalone ELF, with the core and a freestanding C library.
CROSS_COMPILE = arm-none-eabi-
MICROPY_ROM_TEXT_COMPRESSION = 0
CFLAGS += -I. -I$(TOP) -I$(BUILD)
CFLAGS += -std=c99 -Wall -Werror -Os -DNDEBUG -flto -ffreestanding
CFLAGS += -mcpu=cortex-m4 -mthumb -msoft-float -fdata-sections -ffunction-sections
LDFLAGS += -nostdlib -T stm32f405.ld -Wl,--gc-sections,-Map,$(BUILD)/firmware.map

include $(TOP)/py/py.mk

SRC_C = main.c system.c shared/libc/string0.c shared/runtime/gchelper_native.c
OBJ = $(PY_CORE_O) $(addprefix $(BUILD)/,$(SRC_C:.c=.o)) $(BUILD)/shared/runtime/gchelper_thumb2.o

all: $(BUILD)/firmware.elf

$(BUILD)/firmware.elf: $(OBJ) stm32f405.ld
	$(ECHO) "LINK $@"
	$(Q)$(CC) $(CFLAGS) $(LDFLAGS) -o $@ $(OBJ) -lgcc
	$(Q)$(SIZE) $@

include $(TOP)/py/mkrules.mk
