# mpbuild discovers PYBV11 under ports/stm32, but this benchmark uses only
# the MicroPython core and the bare-arm port, not the STM32 feature set.
.PHONY: all submodules
all:
	$(MAKE) -C ../bare-arm

submodules:
