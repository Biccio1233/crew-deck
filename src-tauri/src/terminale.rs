//! Comandi del terminale interno: collegano il servizio PTY (`pty.rs`) all'interfaccia.
//! L'output arriva su un canale per sessione come byte grezzi; i cambi di stato come evento `terminale-stato`.
use crate::pty::{Event, Info, PtyService, SessionConfig};
use serde::Serialize;
use std::path::PathBuf;
use tauri::{ipc::{Channel, InvokeResponseBody}, AppHandle, Emitter, State};

#[derive(Clone, Serialize)]
struct CambioStato {
    id: u64,
    codice: Option<u32>,
    errore: Option<String>,
}

/// Sessione aperta: l'interfaccia riceve la cartella vera, così una scheda nuova parte da lì (non da «~»).
#[derive(Serialize)]
pub struct Aperta {
    id: u64,
    cartella: String,
}

/// Cartella in cui parte la shell: quella indicata, altrimenti la home.
fn cartella_di_partenza(cartella: Option<String>) -> Result<PathBuf, String> {
    let dir = match cartella {
        Some(c) if !c.is_empty() => PathBuf::from(c),
        _ => dirs::home_dir().ok_or("Cartella home non trovata.")?,
    };
    if !dir.is_dir() {
        return Err(format!("La cartella non esiste o non è accessibile: {}", dir.display()));
    }
    Ok(dir)
}

/// Apre una sessione nella cartella indicata (o nella home) e manda l'output sul canale.
#[tauri::command]
pub fn term_apri(app: AppHandle, pty: State<PtyService>, cartella: Option<String>, cols: u16, rows: u16, output: Channel<InvokeResponseBody>) -> Result<Aperta, String> {
    let dir = cartella_di_partenza(cartella)?;
    let testo = dir.to_string_lossy().into_owned();
    // l'ascoltatore è registrato prima che la shell scriva: il primo prompt non si perde
    let id = pty.create(SessionConfig { working_directory: dir }, cols, rows, move |id| Box::new(move |e: &Event| match e {
        Event::Output(b) => output.send(InvokeResponseBody::Raw(b.clone())).is_ok(),
        Event::Exit(c) => { let _ = app.emit("terminale-stato", CambioStato { id, codice: Some(*c), errore: None }); true }
        Event::Error(m) => { let _ = app.emit("terminale-stato", CambioStato { id, codice: None, errore: Some(m.clone()) }); true }
    })).map_err(|e| format!("La shell non è partita: {e}"))?;
    Ok(Aperta { id, cartella: testo })
}

#[tauri::command]
pub fn term_scrivi(pty: State<PtyService>, id: u64, dati: String) -> Result<(), String> {
    pty.write(id, dati.as_bytes()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn term_ridimensiona(pty: State<PtyService>, id: u64, cols: u16, rows: u16) -> Result<(), String> {
    pty.resize(id, cols, rows).map_err(|e| e.to_string())
}

/// Termina la sessione: l'interfaccia lo chiama solo dopo la conferma dell'utente se il processo è vivo.
#[tauri::command]
pub fn term_chiudi(pty: State<PtyService>, id: u64) {
    pty.kill(id);
}

#[tauri::command]
pub fn term_elenco(pty: State<PtyService>) -> Vec<Info> {
    pty.elenco()
}

/// Chiusura della finestra confermata dall'utente: termina tutte le sessioni ed esce.
#[tauri::command]
pub fn term_esci(app: AppHandle, pty: State<PtyService>) {
    pty.kill_tutte();
    app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::cartella_di_partenza;

    #[test]
    fn senza_cartella_parte_dalla_home_vera() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(cartella_di_partenza(None).unwrap(), home);
        assert_eq!(cartella_di_partenza(Some(String::new())).unwrap(), home);
    }

    #[test]
    fn la_tilde_non_e_una_cartella() {
        // la scheda nuova deve ricevere la cartella vera della scheda attiva, mai «~»
        assert!(cartella_di_partenza(Some("~".into())).is_err());
        let tmp = std::env::temp_dir();
        assert_eq!(cartella_di_partenza(Some(tmp.to_string_lossy().into())).unwrap(), tmp);
    }
}
