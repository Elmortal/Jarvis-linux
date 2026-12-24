//! Системные библиотеки, которые подключаются на ходу: без них программа запускается, но часть
//! возможностей недоступна.

use std::ffi::{CStr, CString, c_char, c_void};

pub struct Library(*mut c_void);

// SAFETY: это номер открытой библиотеки, она никогда не закрывается, а dlsym можно звать из любого потока
unsafe impl Send for Library {}
unsafe impl Sync for Library {}

impl Library {
    /// Первая библиотека из списка имён или путей, которая открылась; иначе — причина.
    pub fn open(names: &[&str]) -> Result<Library, String> {
        Self::open_with(names, libc::RTLD_NOW | libc::RTLD_LOCAL)
    }

    pub fn open_with(names: &[&str], flags: i32) -> Result<Library, String> {
        let mut why = String::new();
        for name in names {
            let Ok(name) = CString::new(*name) else { continue };
            // SAFETY: строка заканчивается нулём; dlerror возвращает строку, живую до следующего вызова
            unsafe {
                let lib = libc::dlopen(name.as_ptr(), flags);
                if !lib.is_null() {
                    return Ok(Library(lib));
                }
                let error: *const c_char = libc::dlerror();
                if why.is_empty() && !error.is_null() {
                    why = CStr::from_ptr(error).to_string_lossy().into_owned();
                }
            }
        }
        Err(why)
    }

    /// Адрес функции как тип `F`.
    ///
    /// # Safety
    /// `F` должен быть указателем на функцию с такой же сигнатурой, как в библиотеке.
    pub unsafe fn get<F: Copy>(&self, name: &str) -> Result<F, String> {
        assert_eq!(size_of::<F>(), size_of::<*mut c_void>());
        let symbol = CString::new(name).map_err(|e| e.to_string())?;
        // SAFETY: размер проверен, за сигнатуру отвечает вызывающий
        unsafe {
            let found = libc::dlsym(self.0, symbol.as_ptr());
            if found.is_null() { Err(format!("нет функции {name}")) } else { Ok(std::mem::transmute_copy(&found)) }
        }
    }
}

/// Объявляет набор функций библиотеки: `functions! { pub struct Name { fn_name: fn(args) -> ret, … } }`.
#[macro_export]
macro_rules! functions {
    ($(#[$doc:meta])* $vis:vis struct $table:ident { $($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?,)* }) => {
        $(#[$doc])*
        #[allow(non_snake_case)]
        $vis struct $table { $($vis $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl $table {
            /// # Safety
            /// Сигнатуры выше должны совпадать с заголовками библиотеки.
            #[allow(clippy::missing_transmute_annotations)]
            unsafe fn load(lib: &$crate::dl::Library) -> Result<Self, String> {
                // SAFETY: условие передано вызывающему
                unsafe { Ok(Self { $($name: lib.get(stringify!($name))?,)* }) }
            }
        }
    };
}
