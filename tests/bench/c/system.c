#include <stddef.h>
#include <stdint.h>
#include <string.h>

#define REG(address) (*(volatile uint32_t *)(address))
#define RCC_AHB1ENR REG(0x40023830)
#define RCC_APB1ENR REG(0x40023840)
#define GPIOA_MODER REG(0x40020000)
#define GPIOA_AFRL  REG(0x40020020)
#define UART4_SR    REG(0x40004c00)
#define UART4_DR    REG(0x40004c04)
#define UART4_BRR   REG(0x40004c08)
#define UART4_CR1   REG(0x40004c0c)

extern uint8_t _estack[], _sidata[], _sdata[], _edata[], _sbss[], _ebss[];
void bare_main(void) __attribute__((noreturn));
void Reset_Handler(void) __attribute__((noreturn));

const uintptr_t isr_vector[] __attribute__((section(".isr_vector"), used)) = {
    (uintptr_t)_estack,
    (uintptr_t)Reset_Handler,
};

void Reset_Handler(void) {
    memcpy(_sdata, _sidata, _edata - _sdata);
    memset(_sbss, 0, _ebss - _sbss);

    RCC_AHB1ENR |= 1 << 0;  // GPIOA
    RCC_APB1ENR |= 1 << 19; // UART4
    (void)RCC_AHB1ENR;
    (void)RCC_APB1ENR;
    // PyBoard X1 (PA0), AF8. UART4 TX only, 115200 baud at the reset 16 MHz HSI.
    GPIOA_AFRL = (GPIOA_AFRL & ~15u) | 8u;
    GPIOA_MODER = (GPIOA_MODER & ~3u) | 2u;
    UART4_BRR = (8 << 4) | 11;
    UART4_CR1 = (1 << 13) | (1 << 3);
    bare_main();
}

void mp_hal_stdout_tx_strn_cooked(const char *data, size_t len) {
    for (; len; --len) {
        while (!(UART4_SR & (1 << 7))) {
        }
        UART4_DR = (uint8_t)*data++;
    }
}
