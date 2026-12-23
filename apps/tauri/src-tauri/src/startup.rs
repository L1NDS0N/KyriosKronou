//! Abertura do banco antes de existir janela.
//!
//! Sem banco não há app, e nesta hora ainda não há tela onde mostrar o erro:
//! no Windows a janela simplesmente não aparecia. O aviso é uma caixa nativa,
//! nos dois idiomas (a preferência de idioma está no banco que não abriu).

use kyrios_core::db::{Db, DbConfig};
use kyrios_core::{paths, Error, Result};

fn open() -> Result<Db> {
    tauri::async_runtime::block_on(Db::open(&DbConfig::Local { path: paths::database_file() }))
}

pub fn open_database() -> Result<Db> {
    let mut result = open();
    if let Err(Error::DataAccess(path)) = &result {
        tracing::error!(path, "esta conta não pode gravar na pasta de dados");
        let ask = format!(
            "Esta conta do Windows não pode gravar os dados do Kyrios Chronos, criados pelo serviço ou por outra conta.\n{path}\n\n\
             Liberar o acesso agora? O Windows vai pedir permissão de administrador. Quem tem esse acesso pode mudar o que o serviço executa.\n\n\
             This Windows account cannot write to the Kyrios Chronos data. Grant access now? Windows will ask for administrator permission."
        );
        if message(&ask, true) {
            match tauri::async_runtime::block_on(crate::service::grant_access()) {
                Ok(()) => result = open(),
                Err(e) => tracing::error!("liberação de acesso: {e:?}"),
            }
        }
    }
    if let Err(e) = &result {
        tracing::error!("banco não abriu: {e}");
        message(&format!("O Kyrios Chronos não conseguiu abrir os dados.\nKyrios Chronos could not open its data.\n\n{e}"), false);
    }
    result
}

/// Caixa nativa; `true` se a pessoa respondeu Sim.
#[cfg(windows)]
fn message(text: &str, question: bool) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONERROR, MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let style = MB_SETFOREGROUND | if question { MB_YESNO | MB_ICONWARNING } else { MB_ICONERROR };
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide("Κύριος Χρόνος").as_ptr(), style) == IDYES }
}

#[cfg(not(windows))]
fn message(text: &str, _question: bool) -> bool {
    eprintln!("{text}");
    false
}
