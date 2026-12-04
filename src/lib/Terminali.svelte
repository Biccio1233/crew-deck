<script lang="ts" module>
  export type Scheda = {
    id: number; cartella: string; nome: string;
    stato: "vivo" | "terminata" | "errore"; codice?: number; errore?: string;
    // titolo annunciato dal terminale (es. un server via ssh) e programma in primo piano
    titolo?: string; programma?: string;
    // terminale della scheda (collega l'agente della Plancia) e agente avviato dal «+»
    tty?: string; agente?: "claude" | "codex";
    // quando è nata (ms) e, se riprende una conversazione, quale («agente:id»)
    nata: number; sessione?: string;
    // dalla shell (OSC 133): al prompt o con un comando in corso; assente = integrazione non attiva.
    // codiceCmd: codice d'uscita dell'ultimo comando, se diverso da zero. nascosta: viva ma fuori dalle schede in alto.
    fase?: "prompt" | "comando"; codiceCmd?: number; nascosta?: boolean;
    // lavori in background o sospesi contati all'ultimo prompt
    lavori?: number;
  };
  /// Sezione = cartella del progetto, senza «/» finale.
  export const sezioneDi = (c: string) => c.replace(/\/+$/, "") || "/";
  export type Scelta = { etichetta: string; valore: string; tipo?: "pri" | "sec" | "pericolo" };
  /// Etichetta della scheda, come in cmux: il titolo se c'è, poi il programma in primo piano, poi la cartella.
  export const etichetta = (s: Scheda) => s.titolo || s.programma || s.nome;
</script>

<script lang="ts">
  // Terminale interno: una scheda per sessione PTY (src-tauri/src/pty.rs).
  // I terminali restano montati anche quando la vista cambia: lo schermo non si perde.
  import { invoke, Channel } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { onMount } from "svelte";
  import { Terminal } from "@xterm/xterm";
  import { FitAddon } from "@xterm/addon-fit";
  import "@xterm/xterm/css/xterm.css";

  // sezione: in alto solo le schede di quella cartella (null = tutte)
  let { schede = $bindable<Scheda[]>([]), attiva = $bindable<number | null>(null), visibile = true, sezione = null as string | null } = $props();
  const inVista = $derived(schede.filter((s) => !s.nascosta && (sezione === null || sezioneDi(s.cartella) === sezione)));

  let host: HTMLDivElement;
  let problema = $state<string | null>(null);
  // Conferma dentro l'app: window.confirm nel webview di Tauri non mostra nulla e risponde sempre «no».
  // <dialog> con showModal(): il resto della pagina diventa inerte, Tab resta dentro, Esc annulla.
  let domanda = $state<{ testo: string; scelte: Scelta[]; risolvi: (v: string | null) => void; prima: Element | null } | null>(null);
  let finestra = $state<HTMLDialogElement>();
  let annullaBtn = $state<HTMLButtonElement>();
  /// Domanda con più scelte; «Annulla» (o Esc) risponde null.
  export function scegli(testo: string, scelte: Scelta[]): Promise<string | null> {
    domanda?.risolvi(null);
    return new Promise((risolvi) => { domanda = { testo, scelte, risolvi, prima: domanda?.prima ?? document.activeElement }; });
  }
  async function chiedi(testo: string, si: string): Promise<boolean> {
    return (await scegli(testo, [{ etichetta: si, valore: "si", tipo: "pericolo" }])) === "si";
  }
  function rispondi(v: string | null) {
    const d = domanda;
    domanda = null;
    finestra?.close();
    d?.risolvi(v);
    // il focus torna dov'era (il terminale, o un controllo di un'altra vista)
    if (d?.prima instanceof HTMLElement && d.prima.isConnected) d.prima.focus();
  }
  $effect(() => {
    if (domanda && finestra && !finestra.open) { finestra.showModal(); annullaBtn?.focus(); }
  });
  // stati arrivati prima che la scheda sia in elenco (shell uscita durante l'avvio)
  const statiInAnticipo = new Map<number, { codice: number | null; errore: string | null }>();
  const terminali = new Map<number, { t: Terminal; fit: FitAddon; el: HTMLDivElement }>();
  const tauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

  const tema = () => {
    const css = getComputedStyle(document.documentElement);
    const v = (n: string, d: string) => css.getPropertyValue(n).trim() || d;
    return { background: v("--bg", "#151311"), foreground: v("--testo", "#eeeae4"), cursor: v("--testo", "#eeeae4"), selectionBackground: "#4a4640" };
  };
  const nomeDi = (c: string) => c.split("/").filter(Boolean).pop() ?? c;

  /// «+»: chiede la cartella (la finestra parte da quella della scheda attiva) e cosa avviare; ⌥ = solo terminale qui.
  export async function nuovaChiedendo(e?: MouseEvent) {
    const qui = schede.find((s) => s.id === attiva)?.cartella;
    if (e?.altKey || !tauri) return nuova(qui);
    try {
      const scelta = await invoke<string | null>("scegli_cartella", { titolo: "In quale cartella lavora il nuovo agente?", da: qui ?? null });
      if (scelta) {
        const cosa = await scegli(`Cosa avvio in «${nomeDi(scelta)}»?`, [
          { etichetta: "Solo terminale", valore: "shell", tipo: "sec" },
          { etichetta: "Codex", valore: "codex" },
          { etichetta: "Claude", valore: "claude" },
        ]);
        if (cosa) await nuova(scelta, cosa === "shell" ? undefined : cosa);
      }
    } catch (err) { problema = String(err); }
    if (attiva !== null) terminali.get(attiva)?.t.focus();
  }

  /// `avvio`: «claude», «codex» o «riprendi:<agente>:<id>» (controllato dal backend).
  export async function nuova(cartella?: string, avvio?: string, sessione?: string) {
    problema = null;
    const dir = cartella ?? schede.find((s) => s.id === attiva)?.cartella;
    const el = document.createElement("div");
    el.className = "term";
    host.appendChild(el);
    const t = new Terminal({ scrollback: 10000, fontFamily: "Menlo, 'SF Mono', monospace", fontSize: 13, cursorBlink: true, macOptionClickForcesSelection: true, theme: tema() });
    const fit = new FitAddon();
    t.loadAddon(fit);
    t.open(el);
    mostraSolo(el);
    fit.fit();
    const output = new Channel<ArrayBuffer | number[]>();
    // il primo output ridisegna tutto: una scheda appena nata, in una finestra in secondo piano, può restare bianca
    let primo = true;
    output.onmessage = (b) => t.write(b instanceof ArrayBuffer ? new Uint8Array(b) : Uint8Array.from(b), primo ? () => { primo = false; fit.fit(); t.refresh(0, t.rows - 1); } : undefined);
    let id: number | undefined, cartellaVera: string, tty: string | null;
    // la shell racconta dov'è: prompt (A), comando partito (C), comando finito con il suo codice (D), cartella (OSC 7)
    // I marcatori possono arrivare prima che la scheda sia in elenco: quanto detto finora resta in `detto`.
    const detto: Partial<Scheda> = {};
    const cambia = (v: Partial<Scheda>) => { Object.assign(detto, v); schede = schede.map((s) => (s.id === id ? { ...s, ...v } : s)); };
    // l'agente parte al primo prompt della nostra shell, così non finisce in una domanda dei file di avvio
    // di zsh né in un altro programma; senza quel prompt non parte e resta la shell
    let daAvviare = avvio;
    const avvia = () => { if (!daAvviare || id === undefined) return; const a = daAvviare; daAvviare = undefined; invoke("term_avvia", { id, avvio: a }).catch((e) => { problema = String(e); }); };
    const segno = crypto.randomUUID();
    t.parser.registerOscHandler(133, (d) => {
      // senza il segno della scheda è output di un programma o di un server remoto: non conta
      const p = d.split(";");
      if (p.pop() !== segno) return true;
      if (p[0] === "A") { cambia({ fase: "prompt", lavori: Number(p[1]) || 0 }); avvia(); }
      else if (p[0] === "C") cambia({ fase: "comando", codiceCmd: undefined });
      else if (p[0] === "D") cambia({ codiceCmd: Number(p[1]) || undefined });
      return true;
    });
    t.parser.registerOscHandler(7, (d) => {
      // vale solo la cartella detta dalla nostra shell al prompt (A arriva subito prima); dentro ssh si ignora
      if (detto.fase !== "prompt") return true;
      try {
        const c = decodeURIComponent(new URL(d).pathname);
        if (c) cambia({ cartella: c, nome: nomeDi(c) });
      } catch { /* indirizzo non valido: si ignora */ }
      return true;
    });
    try {
      ({ id, cartella: cartellaVera, tty } = await invoke<{ id: number; cartella: string; tty: string | null }>("term_apri", { cartella: dir ?? null, segno, cols: t.cols, rows: t.rows, output }));
    } catch (e) {
      t.dispose(); el.remove();
      problema = String(e);
      if (attiva !== null) mostraSolo(terminali.get(attiva)?.el);
      return;
    }
    terminali.set(id, { t, fit, el });
    if (detto.fase === "prompt") avvia();
    // In ordine: un tasto non deve superare quello prima.
    // ponytail: onBinary (vecchie codifiche del mouse) passa come testo; con byte > 127 servirà un comando a parte.
    let coda = Promise.resolve();
    const scrivi = (dati: string) => { coda = coda.then(() => invoke<void>("term_scrivi", { id, dati })).catch((e) => { problema = String(e); }); };
    t.onData(scrivi);
    t.onBinary(scrivi);
    // con il titolo si legge subito anche il programma: un titolo mandato appena parte ssh non va perso al giro dopo
    t.onTitleChange((titolo) => {
      schede = schede.map((s) => (s.id === id ? { ...s, titolo: titolo.trim().slice(0, 80) || undefined } : s));
      leggiProgramma(id, true);
    });
    t.onResize(({ cols, rows }) => { invoke("term_ridimensiona", { id, cols, rows }).catch(() => {}); });
    const agente = avvio?.match(/(claude|codex)/)?.[1] as Scheda["agente"];
    schede = [...schede, { id, cartella: cartellaVera, nome: nomeDi(cartellaVera), stato: "vivo", tty: tty ?? undefined, agente, nata: Date.now(), sessione, ...detto }];
    const giaFinita = statiInAnticipo.get(id);
    if (giaFinita) { statiInAnticipo.delete(id); applicaStato(id, giaFinita); }
    attiva = id;
    t.focus();
  }

  export async function chiudi(id: number) {
    const s = schede.find((x) => x.id === id);
    // al prompt non gira niente: si chiude e basta. Con un comando in corso (o senza integrazione, dove
    // non si può sapere) si chiede: «Nascondi» la toglie dalle schede in alto e la lascia viva nella colonna.
    if (s?.stato === "vivo" && (s.fase !== "prompt" || s.lavori)) {
      const cosa = s.fase === "comando" ? "c'è un comando in corso" : s.fase === "prompt" ? "ci sono lavori in background" : "non so se gira qualcosa";
      const scelta = await scegli(`In «${etichetta(s)}» ${cosa}. Che cosa faccio?`, [
        { etichetta: "Nascondi", valore: "nascondi", tipo: "sec" },
        { etichetta: "Termina e chiudi", valore: "chiudi", tipo: "pericolo" },
      ]);
      if (scelta === "nascondi") {
        schede = schede.map((x) => (x.id === id ? { ...x, nascosta: true } : x));
        if (attiva === id) attiva = schede.find((x) => !x.nascosta)?.id ?? null;
        return;
      }
      if (scelta !== "chiudi") return;
    }
    await invoke("term_chiudi", { id }).catch(() => {});
    terminali.get(id)?.t.dispose();
    terminali.get(id)?.el.remove();
    terminali.delete(id);
    const i = schede.findIndex((x) => x.id === id);
    schede = schede.filter((x) => x.id !== id);
    if (attiva === id) attiva = (schede.slice(i).find((x) => !x.nascosta) ?? schede.slice(0, i).reverse().find((x) => !x.nascosta))?.id ?? null;
  }

  /// Porta in vista una scheda (anche nascosta) e la rende attiva.
  export function mostra(id: number) {
    schede = schede.map((x) => (x.id === id && x.nascosta ? { ...x, nascosta: false } : x));
    attiva = id;
  }

  // programma in primo piano: al massimo una lettura alla volta per scheda (un server che cambia titolo
  // di continuo non accoda letture). Quando il programma cambia, il titolo vecchio non vale più, tranne
  // se la lettura nasce dal titolo stesso (ssh che annuncia il server appena parte).
  const inLettura = new Set<number>();
  async function leggiProgramma(id: number, daTitolo = false) {
    if (inLettura.has(id)) return;
    inLettura.add(id);
    try {
      const p = (await invoke<string | null>("term_primo_piano", { id }).catch(() => null)) ?? undefined;
      schede = schede.map((x) => x.id !== id || x.programma === p ? x
        : { ...x, programma: p, titolo: daTitolo || (p && x.programma) ? x.titolo : undefined });
    } finally { inLettura.delete(id); }
  }

  function applicaStato(id: number, p: { codice: number | null; errore: string | null }) {
    schede = schede.map((s) => s.id !== id ? s : p.errore !== null
      ? { ...s, stato: "errore", errore: p.errore }
      : { ...s, stato: "terminata", codice: p.codice ?? undefined });
    terminali.get(id)?.t.write(`\r\n\x1b[2m[sessione terminata${p.codice !== null ? ` · codice ${p.codice}` : ""}]\x1b[0m\r\n`);
  }

  function mostraSolo(el: HTMLDivElement | undefined) {
    for (const c of host.children) (c as HTMLElement).style.display = c === el ? "block" : "none";
  }

  // cambio di scheda o di vista: si mostra la scheda attiva e la si adatta allo spazio
  $effect(() => {
    const voce = attiva !== null ? terminali.get(attiva) : undefined;
    // nessuna scheda in vista (tutte chiuse o nascoste): il riquadro resta vuoto
    if (!voce) { mostraSolo(undefined); return; }
    if (!visibile) return;
    mostraSolo(voce.el);
    requestAnimationFrame(() => { voce.fit.fit(); voce.t.focus(); });
  });

  onMount(() => {
    if (!tauri) return;
    const osserva = new ResizeObserver(() => { if (attiva !== null && visibile) terminali.get(attiva)?.fit.fit(); });
    osserva.observe(host);
    const stato = listen<{ id: number; codice: number | null; errore: string | null }>("terminale-stato", ({ payload: p }) => {
      if (schede.some((s) => s.id === p.id)) applicaStato(p.id, p);
      else statiInAnticipo.set(p.id, p);
    });
    const uscita = listen("chiusura-richiesta", async () => {
      const vive = schede.filter((s) => s.stato === "vivo").length;
      if (await chiedi(`${vive === 1 ? "C'è un terminale aperto" : `Ci sono ${vive} terminali aperti`}: chiudendo Crew Deck verranno terminati.`, "Termina ed esci")) invoke("term_esci");
    });
    // programma in primo piano: quando cambia (si entra o si esce da ssh) il vecchio titolo non vale più
    const guarda = setInterval(() => { for (const s of schede) if (s.stato === "vivo") leggiProgramma(s.id); }, 1500);
    if (schede.length === 0) nuova();
    return () => { clearInterval(guarda); osserva.disconnect(); stato.then((f) => f()); uscita.then((f) => f()); };
  });
</script>

<section class="terminali" class:nascosto={!visibile} aria-label="Terminale">
  <div class="schede" role="tablist" aria-label="Sessioni del terminale">
    {#each inVista as s (s.id)}
      <div class="scheda" class:attiva={s.id === attiva} title={s.cartella}>
        <button role="tab" aria-selected={s.id === attiva} onclick={() => (attiva = s.id)}>
          <span class="pallino {s.stato}" aria-hidden="true"></span>{etichetta(s)}
          {#if s.stato === "terminata"}<span class="nota">· codice {s.codice}</span>{/if}
          {#if s.stato === "errore"}<span class="nota">· disconnessa</span>{/if}
        </button>
        <button class="x" aria-label="Chiudi {etichetta(s)}" onclick={() => chiudi(s.id)}>×</button>
      </div>
    {/each}
    <button class="piu" aria-label="Nuova scheda" title="Nuova scheda: scegli la cartella (⌥ clic: stessa cartella)" onclick={(e) => nuovaChiedendo(e)} disabled={!tauri}>+</button>
  </div>
  {#if problema}<div class="problema" role="alert">{problema}<button onclick={() => (problema = null)}>Chiudi</button></div>{/if}
  {#if !tauri}<p class="vuoto">Il terminale funziona solo nell'app (non nell'anteprima del browser).</p>{/if}
  <div class="host" bind:this={host}></div>
</section>

<!-- fuori dalla sezione: visibile anche quando il terminale è nascosto (⌘Q dalla Plancia) -->
<dialog class="domanda" bind:this={finestra} aria-label="Conferma" oncancel={(e) => { e.preventDefault(); rispondi(null); }}>
  {#if domanda}
    <p>{domanda.testo}</p>
    <div class="bottoni">
      <button class="sec" bind:this={annullaBtn} onclick={() => rispondi(null)}>Annulla</button>
      {#each domanda.scelte as c (c.valore)}
        <button class={c.tipo ?? "pri"} onclick={() => rispondi(c.valore)}>{c.etichetta}</button>
      {/each}
    </div>
  {/if}
</dialog>

<style>
  .terminali { display: flex; flex-direction: column; flex: 1; min-width: 0; min-height: 0; background: var(--bg); }
  .nascosto { display: none; }
  .schede { display: flex; align-items: stretch; gap: 2px; padding: 6px 8px 0; border-bottom: 1px solid var(--bordo); background: var(--pannello); overflow-x: auto; }
  .scheda { display: flex; align-items: center; border-radius: 6px 6px 0 0; color: var(--testo-2); }
  .scheda.attiva { background: var(--bg); color: var(--testo); }
  .scheda [role="tab"] { max-width: 240px; overflow: hidden; text-overflow: ellipsis; }
  .scheda button { border: 0; background: transparent; cursor: pointer; padding: 6px 8px; display: flex; align-items: center; gap: 6px; white-space: nowrap; }
  .scheda .x { padding: 6px 8px 6px 2px; color: var(--testo-3); }
  .scheda .x:hover { color: var(--testo); }
  .nota { color: var(--testo-3); font-size: 12px; }
  .pallino { width: 7px; height: 7px; border-radius: 50%; background: var(--testo-3); }
  .pallino.vivo { background: oklch(0.72 0.12 150); }
  .pallino.errore { background: oklch(0.65 0.17 30); }
  .piu { border: 0; background: transparent; color: var(--testo-2); cursor: pointer; padding: 4px 10px; font-size: 16px; }
  .piu:hover:enabled { color: var(--testo); }
  .host { flex: 1; min-height: 0; position: relative; }
  .host :global(.term) { position: absolute; inset: 6px 4px 4px 10px; }
  .problema { display: flex; justify-content: space-between; gap: 12px; padding: 8px 12px; background: oklch(0.32 0.06 40); color: var(--testo); }
  .problema button { border: 1px solid var(--bordo); background: transparent; border-radius: 6px; cursor: pointer; }
  .vuoto { color: var(--testo-3); padding: 16px; }
  .domanda::backdrop { background: oklch(0 0 0 / 0.35); }
  .domanda { max-width: 420px; padding: 16px 18px; border: 1px solid var(--bordo); border-radius: 10px; background: var(--pannello); color: var(--testo); box-shadow: 0 12px 32px oklch(0 0 0 / 0.3); }
  .domanda p { margin: 0 0 14px; line-height: 1.45; }
  .bottoni { display: flex; justify-content: flex-end; gap: 8px; }
  .bottoni button { padding: 6px 12px; border-radius: 6px; cursor: pointer; border: 1px solid var(--bordo); background: transparent; color: var(--testo); }
  .bottoni .pericolo { background: oklch(0.55 0.17 30); border-color: transparent; color: white; }
  .bottoni .pri { background: var(--testo); border-color: var(--testo); color: var(--bg); font-weight: 600; }
</style>
