//! Integrazione con zsh: la shell dice quando è al prompt, quando parte un comando, con che codice
//! finisce (OSC 133) e in che cartella si trova (OSC 7). Si ottiene con uno `ZDOTDIR` temporaneo i cui
//! file caricano quelli dell'utente (zshenv, zprofile, zshrc, zlogin: la shell parte con `-l -i`) e poi
//! aggiungono due ganci. Alla fine `ZDOTDIR` torna quello dell'utente.
use std::path::PathBuf;
use std::sync::OnceLock;

/// Carica il file dell'utente con il suo `ZDOTDIR`, poi rimette quello temporaneo.
/// Niente funzioni: un `typeset` nel file dell'utente deve restare globale.
fn carica(file: &str) -> String {
    format!(
        "CREWDECK_TMP=${{CREWDECK_TMP:-$ZDOTDIR}}\n\
         if [[ -n $CREWDECK_ZDOTDIR ]]; then ZDOTDIR=$CREWDECK_ZDOTDIR; else unset ZDOTDIR; fi\n\
         [[ -f ${{ZDOTDIR:-$HOME}}/{file} ]] && . ${{ZDOTDIR:-$HOME}}/{file}\n\
         [[ -n $ZDOTDIR ]] && CREWDECK_ZDOTDIR=$ZDOTDIR\n"
    )
}

const TORNA: &str = "ZDOTDIR=$CREWDECK_TMP\n";

// ponytail: nel percorso di OSC 7 si codificano solo «%» e spazio; altri caratteri speciali passano
// come sono. Si supera con una codifica completa byte per byte.
const GANCI: &str = r#"
_crewdeck_precmd() {
  local r=$? p=${PWD//\%/%25}
  printf '\e]133;D;%s\a\e]7;file://%s%s\a\e]133;A\a' "$r" "$HOST" "${p// /%20}"
}
_crewdeck_preexec() { printf '\e]133;C\a' }
precmd_functions+=(_crewdeck_precmd)
preexec_functions+=(_crewdeck_preexec)
"#;

const FINE: &str = "if [[ -n $CREWDECK_ZDOTDIR ]]; then ZDOTDIR=$CREWDECK_ZDOTDIR; else unset ZDOTDIR; fi\nunset CREWDECK_ZDOTDIR CREWDECK_TMP\n";

/// Cartella con i quattro file, creata una volta per processo. `None` se non si riesce a scriverla:
/// la shell parte lo stesso, senza integrazione.
pub fn zdotdir() -> Option<&'static PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::Builder::new().prefix("crew-deck-zsh-").tempdir().ok()?.keep();
        let file = [
            (".zshenv", carica(".zshenv") + TORNA),
            (".zprofile", carica(".zprofile") + TORNA),
            (".zshrc", carica(".zshrc") + TORNA + GANCI),
            (".zlogin", carica(".zlogin") + FINE),
        ];
        for (nome, testo) in file {
            std::fs::write(dir.join(nome), testo).ok()?;
        }
        Some(dir)
    })
    .as_ref()
}
