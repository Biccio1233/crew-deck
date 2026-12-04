# Sezioni e agenti — piano di lavoro

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Crew Deck come terminale degli agenti: «+» avvia un agente, la colonna mostra sezioni (cartelle) con i loro agenti, in alto le schede della sezione, clic sull'agente = sua scheda.

**Architecture:** Il backend dà a ogni scheda il suo `tty` (`MasterPty::tty_name`) e può avviare un comando iniziale nella shell. L'interfaccia raggruppa per cartella agenti della Plancia e schede, e collega agente e scheda quando `posizione.tty` coincide con il `tty` della scheda.

**Tech Stack:** Tauri 2, Rust (portable-pty 0.9), Svelte 5, xterm.js 6.

**Spec:** `docs/superpowers/specs/2026-12-03-sezioni-agenti-design.md`

## Global Constraints

- Nessuna dipendenza nuova.
- Testo dell'interfaccia in italiano; nessun nome di persona né percorso personale nei file versionati (repo pubblico).
- Il comando d'avvio è uno di tre fissi (`claude`, `codex`, nessuno): mai testo libero dalla pagina verso la shell oltre a `term_scrivi`.
- Riprendere: `claude --resume <id>`, `codex resume <id>` (come `azioni.rs:128`), con `id` controllato (solo caratteri `[A-Za-z0-9-]`).

## Review Focus

1. Due schede nella stessa cartella con due agenti: ognuno resta collegato alla sua scheda (il `tty` è per scheda, non per cartella).
2. Agente avviato a mano dentro una scheda (non dal «+»): deve collegarsi lo stesso.
3. Cartella con `/` finale o simbolica: stessa sezione dell'agente (normalizzare togliendo la `/` finale).
4. «Sposta qui» con la copia esterna ancora viva: non riprendere finché non è chiusa.
5. Id di sessione con caratteri strani: rifiutato, nessun comando scritto.

---

### Task 1: tty della scheda e comando d'avvio (backend)

**Files:** Modify `src-tauri/src/pty.rs`, `src-tauri/src/terminale.rs`, `src-tauri/src/lib.rs`

**Interfaces — Produces:**
- `Info { id, cartella, stato, tty: Option<String> }` (campo nuovo `tty`, es. `"/dev/ttys012"`).
- `term_apri(..., avvio: Option<String>)` → `Aperta { id, cartella, tty: Option<String> }`; `avvio` ∈ {`"claude"`, `"codex"`, `"riprendi:claude:<id>"`, `"riprendi:codex:<id>"`}, altrimenti errore `"Avvio non valido."`; il comando si scrive nella shell seguito da `\r` subito dopo la creazione.
- `fn comando_avvio(avvio: &str) -> Result<String, String>` in `terminale.rs`.

- [ ] Test `pty.rs`: `each_tab_has_its_own_tty` — due sessioni, `elenco()` dà due `tty` diversi, entrambi `Some` e che iniziano con `/dev/tty`.
- [ ] Test `terminale.rs`: `comando_avvio("claude") == Ok("claude")`, `("riprendi:codex:abc-123") == Ok("codex resume abc-123")`, `("riprendi:claude:a;rm") ` è `Err`, `("bash")` è `Err`.
- [ ] Verifica che falliscano, implementa, `cargo test --quiet` verde, commit.

### Task 2: sezioni nella colonna e schede della sezione (interfaccia)

**Files:** Modify `src/routes/+page.svelte`, `src/lib/Terminali.svelte`

**Interfaces — Consumes:** Task 1 (`tty` in `Aperta`). **Produces:** `Scheda.tty?: string`, `Scheda.agente?: "claude" | "codex"`; in `Terminali`: prop `sezione: string | null` (mostra in alto solo le schede con quella cartella; `null` = tutte), `export function nuova(cartella?: string, avvio?: string)`.

- [ ] Sezione = cartella senza `/` finale; nome = ultima parte. Colonna: per ogni sezione, intestazione con nome e numero, sotto le righe agente (riuso delle righe della Plancia) e le schede senza agente («shell»). Ordine: sezioni con qualcuno che aspetta, poi per ultima attività.
- [ ] Collegamento: agente ↔ scheda se `s.posizione?.tty === scheda.tty`; l'agente collegato mostra «qui» invece di «in cmux».
- [ ] Filtri della Plancia restano in cima; le sezioni seguono il filtro.
- [ ] `svelte-check` 0 errori, commit.

### Task 3: «+» con scelta dell'agente e clic sull'agente

**Files:** Modify `src/lib/Terminali.svelte`, `src/routes/+page.svelte`

- [ ] «+»: dopo la cartella, un piccolo menu Claude · Codex · Solo terminale (dentro l'app, `<dialog>` come la conferma); ⌥ clic = stessa cartella, solo terminale.
- [ ] Clic su un agente: collegato a una scheda → `vista = "terminale"`, sezione e scheda attive; finito o chiuso → `nuova(cartella, "riprendi:<agente>:<id>")`; vivo fuori → dialogo «Vai in <app>» / «Sposta qui»; «Sposta qui» spiega di chiudere prima la copia esterna e riprende solo quando la Plancia la vede chiusa (altrimenti messaggio «È ancora aperta in <app>»).
- [ ] Build, prova a mano: «+» Claude, due agenti nella stessa cartella, clic su agente finito, clic su agente in cmux; commit; diario del progetto.
