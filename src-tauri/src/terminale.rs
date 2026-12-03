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

/// Apre una sessione nella cartella indicata (o nella home) e manda l'output sul canale.
#[tauri::command]
pub fn term_apri(app: AppHandle, pty: State<PtyService>, cartella: Option<String>, cols: u16, rows: u16, output: Channel<InvokeResponseBody>) -> Result<u64, String> {
    let dir = match cartella {
        Some(c) if !c.is_empty() => PathBuf::from(c),
        _ => dirs::home_dir().ok_or("Cartella home non trovata.")?,
    };
    if !dir.is_dir() {
        return Err(format!("La cartella non esiste o non è accessibile: {}", dir.display()));
    }
    let id = pty.create(SessionConfig { working_directory: dir }, cols, rows).map_err(|e| format!("La shell non è partita: {e}"))?;
    pty.subscribe(id, move |e: &Event| match e {
        Event::Output(b) => output.send(InvokeResponseBody::Raw(b.clone())).is_ok(),
        Event::Exit(c) => { let _ = app.emit("terminale-stato", CambioStato { id, codice: Some(*c), errore: None }); true }
        Event::Error(m) => { let _ = app.emit("terminale-stato", CambioStato { id, codice: None, errore: Some(m.clone()) }); true }
    }).map_err(|e| e.to_string())?;
    Ok(id)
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
