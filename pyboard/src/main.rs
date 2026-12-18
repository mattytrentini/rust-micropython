#![no_std]
#![no_main]

#[path = "../../src/capacity.rs"]
mod capacity;

use core::{fmt, panic::PanicInfo};
use mpy_run::ObjectArena;
use static_cell::ConstStaticCell;

const BYTECODE: &[u8] = include_bytes!(env!("MPY_FILE"));
const MODULES: &[mpy_run::ModuleImage<'static>] = include!(concat!(env!("OUT_DIR"), "/modules.rs"));
const METADATA_BYTES: usize = match capacity::capacity_bytes(option_env!("MPY_METADATA_BYTES")) {
    Some(bytes) => bytes,
    None => panic!("MPY_METADATA_BYTES must be a decimal multiple of 256 from 256 to 4096"),
};

// Python objects stay in the dedicated arena. Only Rust-side VM data is
// allocated here, and no Rust interrupt handler allocates.
#[global_allocator]
static ALLOCATOR: emballoc::Allocator<METADATA_BYTES> = emballoc::Allocator::new();
static OBJECTS: ConstStaticCell<ObjectArena> = ConstStaticCell::new(ObjectArena::new());

fn run(out: &mut dyn fmt::Write) -> bool {
    let arena = OBJECTS.take();
    match arena.run_with_modules(BYTECODE, &MODULES, out) {
        Ok(()) => true,
        Err(err) => {
            let _ = out
                .write_str("mpy: ")
                .and_then(|()| err.write_to(out))
                .and_then(|()| out.write_str("\n"));
            false
        }
    }
}

#[cfg(feature = "flash")]
mod flash {
    use super::*;
    use cortex_m_rt::entry;
    use stm32f4::stm32f405::{Peripherals, UART4};

    struct Uart(UART4);

    impl fmt::Write for Uart {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            for byte in text.bytes() {
                while self.0.sr().read().txe().bit_is_clear() {}
                self.0.dr().write(|w| w.dr().set(u16::from(byte)));
            }
            Ok(())
        }
    }

    #[entry]
    fn main() -> ! {
        let p = Peripherals::take().unwrap();
        p.RCC.ahb1enr().modify(|_, w| w.gpioaen().set_bit());
        p.RCC.apb1enr().modify(|_, w| w.uart4en().set_bit());
        // Read back both clock enables before accessing the peripherals.
        let _ = p.RCC.ahb1enr().read();
        let _ = p.RCC.apb1enr().read();
        // PyBoard X1 (PA0), AF8. UART4 TX only, 115200 baud from the reset 16 MHz HSI.
        p.GPIOA.afrl().modify(|_, w| w.afrl0().af8());
        p.GPIOA.moder().modify(|_, w| w.moder0().alternate());
        p.UART4.brr().write(|w| {
            w.div_mantissa().set(8);
            w.div_fraction().set(11)
        });
        p.UART4.cr1().write(|w| w.ue().set_bit().te().set_bit());

        run(&mut Uart(p.UART4));
        loop {
            cortex_m::asm::wfi();
        }
    }
}

#[cfg(feature = "ram-probe")]
mod ram_probe {
    use super::*;

    // The linker retains this function pointer as the image's first word.
    // It carries the Thumb bit and the relocated address, without custom symbols
    // or any pointers entering Rust from the caller.
    #[used]
    static RAM_ENTRY: extern "C" fn() -> *const Output = ram_entry;

    #[repr(C)]
    struct Output {
        length: i32,
        bytes: [u8; 512],
    }

    impl fmt::Write for Output {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            let start = self.length as usize;
            let end = start.checked_add(text.len()).ok_or(fmt::Error)?;
            self.bytes
                .get_mut(start..end)
                .ok_or(fmt::Error)?
                .copy_from_slice(text.as_bytes());
            self.length = end as i32;
            Ok(())
        }
    }

    static OUTPUT: ConstStaticCell<Output> = ConstStaticCell::new(Output {
        length: 0,
        bytes: [0; 512],
    });

    extern "C" fn ram_entry() -> *const Output {
        // Keep output in the loaded image; a second call cannot overwrite it.
        let Some(out) = OUTPUT.try_take() else {
            return core::ptr::null();
        };
        if !run(out) {
            out.length = -out.length - 1;
        }
        out
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    loop {
        cortex_m::asm::wfi();
    }
}
