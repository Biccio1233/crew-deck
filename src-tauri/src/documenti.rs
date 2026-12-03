//! Documenti Markdown del progetto: lettura confinata alla cartella e salvataggio sicuro.
//! Portato da Scrittoio (prova tecnica del 02/12/2026).
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

fn result<T, E: std::fmt::Display>(value: Result<T, E>) -> Result<T, String> {
    value.map_err(|error| error.to_string())
}

/// Il percorso deve stare dentro `root` (anche dopo i collegamenti simbolici) ed essere un file `.md`.
pub fn checked_file(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let path = result(path.canonicalize())?;
    if !path.starts_with(root) || !path.is_file()
        || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("md")) {
        return Err("Scegli un file Markdown nella cartella del progetto.".into());
    }
    Ok(path)
}

/// Salva `text` solo se il file sul disco è ancora `original`; scrive su un file temporaneo e poi lo sostituisce.
pub fn write_markdown(root: &Path, path: &Path, text: &str, original: &str) -> Result<(), String> {
    let path = checked_file(root, path)?;
    if result(fs::read_to_string(&path))? != original {
        return Err("Il file è cambiato sul disco. Le modifiche in questa finestra sono ancora disponibili.".into());
    }
    if text == original {
        return Ok(());
    }
    let mut temporary = result(tempfile::NamedTempFile::new_in(path.parent().ok_or("Percorso file non valido.")?))?;
    result(temporary.as_file().set_permissions(result(fs::metadata(&path))?.permissions()))?;
    result(temporary.write_all(text.as_bytes()))?;
    result(temporary.as_file().sync_all())?;
    result(temporary.persist(&path))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markdown_saves_exact_bytes_and_rejects_outside_files_and_external_changes() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let path = root.join("note.md");
        let text = "---\ntitle: Notes\n---\n\n# Original\n\n<details>Raw</details>\n";
        fs::write(&path, text).unwrap();
        let edited = text.replace("Original", "Modificato");
        write_markdown(&root, &path, &edited, text).unwrap();
        assert_eq!(fs::read(&path).unwrap(), edited.as_bytes());
        assert!(write_markdown(&root, &path, "vecchio", text).is_err());
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("outside.md");
        fs::write(&secret, "fuori").unwrap();
        let link = root.join("outside.md");
        std::os::unix::fs::symlink(secret, &link).unwrap();
        assert!(checked_file(&root, &link).is_err());
    }
}
