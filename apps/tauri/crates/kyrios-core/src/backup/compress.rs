//! Compressão do dump.
//!
//! `.zip` é feito aqui, em Rust: o Electron dependia do 7-Zip ou caía no
//! `Compress-Archive` do PowerShell, que monta o comando com o caminho entre
//! aspas simples (apóstrofo no caminho quebrava). `.7z` continua exigindo o
//! 7-Zip instalado.

use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::process;

pub fn find_7z(configured: Option<&str>) -> Option<PathBuf> {
    let mut c = vec![PathBuf::from(r"C:\Program Files\7-Zip\7z.exe"), PathBuf::from(r"C:\Program Files (x86)\7-Zip\7z.exe"), PathBuf::from(r"C:\ProgramData\chocolatey\bin\7z.exe")];
    if let Ok(pf) = std::env::var("ProgramFiles") {
        c.push(Path::new(&pf).join(r"7-Zip\7z.exe"));
    }
    process::find_tool(configured, &c, &["7z.exe", "7z", "7za"])
}

/// Zip com uma entrada (o nome do arquivo de origem), em fluxo: dump de
/// dezenas de GB não passa pela memória.
pub fn zip_file(input: &Path, output: &Path, level: u8) -> std::io::Result<()> {
    let name = input.file_name().and_then(|n| n.to_str()).unwrap_or("backup").to_string();
    let mut zip = zip::ZipWriter::new(BufWriter::new(File::create(output)?));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(level.clamp(1, 9) as i64))
        // Dump > 4 GB precisa de ZIP64; ligar sempre custa alguns bytes.
        .large_file(true);
    zip.start_file(name, opts).map_err(std::io::Error::other)?;
    std::io::copy(&mut BufReader::new(File::open(input)?), &mut zip)?;
    zip.finish().map_err(std::io::Error::other)?.into_inner().map_err(|e| e.into_error())?;
    Ok(())
}

pub async fn seven_zip(tool: &Path, input: &Path, output: &Path, level: u8, timeout: Duration) -> Result<(), String> {
    let args = vec!["a".into(), "-t7z".into(), format!("-mx={}", level.clamp(1, 9)), "-y".into(), output.display().to_string(), input.display().to_string()];
    let r = process::run(tool, &args, timeout).await.map_err(|e| e.to_string())?;
    if r.success() { Ok(()) } else { Err(r.message()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn zip_tem_o_conteudo_e_o_nome_do_dump() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("erp_1.sql");
        std::fs::write(&src, "CREATE TABLE t (x int); -- ção\n".repeat(1000)).unwrap();
        let out = d.path().join("erp_1.sql.zip");
        zip_file(&src, &out, 9).unwrap();
        let mut a = zip::ZipArchive::new(File::open(&out).unwrap()).unwrap();
        let mut e = a.by_name("erp_1.sql").unwrap();
        let mut s = String::new();
        e.read_to_string(&mut s).unwrap();
        assert_eq!(s, std::fs::read_to_string(&src).unwrap());
        assert!(std::fs::metadata(&out).unwrap().len() < 2000);
    }
}
