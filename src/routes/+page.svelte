<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { onMount } from "svelte";
  import Icona from "$lib/Icona.svelte";
  import Carteggio from "$lib/Carteggio.svelte";
  import Debriefing from "$lib/Debriefing.svelte";
  import Terminali, { type Scheda, etichetta, sezioneDi } from "$lib/Terminali.svelte";

  type Stato = "aspetta" | "lavora" | "finito" | "inattivo";
  type Vista = {
    id: string; agente: "claude" | "codex" | "pi"; cartella: string | null; progetto: string;
    titolo: string | null; modello: string | null; richiesta: string | null; n_richieste: number;
    inizio: number | null; ultima_attivita: number; ruolo: string; costo_usd: number | null; errori: number;
    automatica: boolean; origine: string | null;
    su_cosa: string | null; esito: string | null; inizio_turno: number | null;
    token: { input: number; output: number; cache_lettura: number; cache_scrittura: number };
    stato: Stato; motivo: string; stimato: boolean; da_quando: number; azione: string;
    file: string; ultima_app: string | null; ultima_risposta: string | null; chiusa: boolean;
    posizione: { app: string; pid: number; tty: string | null; cmux_surface: string | null; incerta: boolean } | null;
  };

  const SEZIONI: { stato: Stato; titolo: string; filtro: string }[] = [
    { stato: "aspetta", titolo: "Ti aspettano", filtro: "Ti aspettano" },
    { stato: "lavora", titolo: "In navigazione", filtro: "Al lavoro" },
    { stato: "finito", titolo: "Al traguardo", filtro: "Finiti" },
    { stato: "inattivo", titolo: "In porto", filtro: "In porto" },
  ];
  const RUOLI: Record<string, string> = {
    tattico: "Tattico", navigatore: "Navigatore", prodiere: "Prodiere",
    grinder: "Grinder", randista: "Randista", timoniere: "Timoniere",
  };
  // cosa fa di più la sessione nel turno corrente, dagli strumenti che usa (engine.rs, fn ruolo)
  const RUOLI_SPIEGA: Record<string, string> = {
    tattico: "Tattico: pianifica, aggiorna la lista delle cose da fare o ti fa domande",
    navigatore: "Navigatore: cerca sul web e legge pagine",
    prodiere: "Prodiere: legge e cerca nei file",
    grinder: "Grinder: scrive e modifica file",
    randista: "Randista: esegue comandi nel terminale",
    timoniere: "Timoniere: coordina aiutanti (sotto-agenti)",
  };
  const AGENTI: Record<string, string> = { claude: "Claude Code", codex: "Codex", pi: "pi" };

  let sessioni = $state<Vista[]>([]);
  // la Plancia sta nella colonna a sinistra, sempre in vista; al centro terminale, Carteggio o Debriefing
  let vista = $state<"terminale" | "carteggio" | "debriefing">("terminale");
  // larghezza della colonna: resta finché l'app è aperta
  let larghezza = $state(400);
  // in alto solo le schede della sezione della scheda attiva
  const sezioneAttiva = $derived.by(() => { const s = schede.find((x) => x.id === schedaAttiva); return s ? sezioneDi(s.cartella) : null; });
  function trascina(e: PointerEvent) {
    const el = e.currentTarget as HTMLElement;
    e.preventDefault(); // niente selezione di testo durante il trascinamento
    el.setPointerCapture(e.pointerId);
    const muovi = (m: PointerEvent) => (larghezza = Math.round(Math.min(Math.max(m.clientX, 260), window.innerWidth * 0.6)));
    const fine = () => { el.removeEventListener("pointermove", muovi); el.removeEventListener("pointerup", fine); };
    el.addEventListener("pointermove", muovi);
    el.addEventListener("pointerup", fine);
  }
  // terminale interno (Terminali.svelte); la barra laterale mostra le sue schede e gli agenti
  let schede = $state<Scheda[]>([]);
  let schedaAttiva = $state<number | null>(null);
  let terminali: Terminali | undefined = $state();
  let destinazione = $state<string | null>(null);
  function scriviA(s: Vista) { destinazione = `${s.agente}:${s.id}`; vista = "carteggio"; }
  let filtro = $state<Stato | "attivi">("attivi");
  let automatiche = $state(false);
  let aperta = $state<string | null>(null);
  let ora = $state(Date.now());
  let caricato = $state(false);
  let espansi = $state<Record<string, boolean>>({});
  const LIMITE = 5;
  const compatta = (st: Stato) => st === "finito" || st === "inattivo";

  let mostraChiuse = $state(false);
  const umane = $derived(sessioni.filter((s) => (automatiche || !s.automatica) && !s.chiusa));
  const chiuse = $derived(sessioni.filter((s) => s.chiusa && (automatiche || !s.automatica)));
  const conta = $derived(
    Object.fromEntries(SEZIONI.map(({ stato }) => [stato, umane.filter((s) => s.stato === stato).length])) as Record<Stato, number>
  );
  const ORDINE: Record<Stato, number> = { aspetta: 0, lavora: 1, finito: 2, inattivo: 3 };
  // agente ↔ scheda di Crew Deck: stesso terminale (tty)
  // Prima la conversazione ripresa in quella scheda (certa). Poi il terminale, ma solo se la conversazione
  // si è mossa dopo la nascita della scheda: una conversazione vecchia della stessa cartella non è l'agente appena avviato.
  const schedaDi = (s: Vista) =>
    schede.find((t) => t.sessione === chiave(s)) ??
    (s.posizione?.tty ? schede.find((t) => t.tty === s.posizione!.tty && !t.sessione && s.ultima_attivita >= t.nata - 5000) : undefined);
  // sezione = cartella del progetto: agenti della Plancia (secondo il filtro) e schede senza agente
  const gruppi = $derived.by(() => {
    const m = new Map<string, { sezione: string; nome: string; agenti: Vista[]; shell: Scheda[]; attivita: number; aspetta: boolean }>();
    const gruppo = (c: string) => {
      const k = sezioneDi(c);
      if (!m.has(k)) m.set(k, { sezione: k, nome: k.split("/").pop() || k, agenti: [], shell: [], attivita: 0, aspetta: false });
      return m.get(k)!;
    };
    for (const s of umane) {
      if (filtro === "attivi" ? s.stato === "inattivo" && !schedaDi(s) : s.stato !== filtro) continue;
      const g = gruppo(s.cartella ?? "senza cartella");
      g.agenti.push(s);
      g.attivita = Math.max(g.attivita, s.ultima_attivita);
      g.aspetta ||= s.stato === "aspetta";
    }
    // una scheda sparisce dall'elenco «shell» solo se la riga del suo agente è davvero in elenco
    const collegate = new Set([...m.values()].flatMap((g) => g.agenti).map(schedaDi).filter(Boolean).map((t) => t!.id));
    for (const t of schede) if (!collegate.has(t.id)) { const g = gruppo(t.cartella); g.shell.push(t); g.attivita = Math.max(g.attivita, ora); }
    for (const g of m.values()) g.agenti.sort((a, b) => Number(!!schedaDi(b)) - Number(!!schedaDi(a)) || ORDINE[a.stato] - ORDINE[b.stato] || b.ultima_attivita - a.ultima_attivita);
    return [...m.values()].sort((a, b) => Number(b.aspetta) - Number(a.aspetta) || b.attivita - a.attivita);
  });
  const naviga = $derived(conta.lavora > 0);
  const conCostoOggi = $derived(
    umane.filter((s) => s.ultima_attivita > ora - 86_400_000 && s.costo_usd).sort((a, b) => b.costo_usd! - a.costo_usd!)
  );
  const costoOggi = $derived(conCostoOggi.reduce((t, s) => t + s.costo_usd!, 0));
  const dettaglioCosti = $derived(
    "Costo stimato a listino nelle ultime 24 ore: lo calcola pi dai prezzi pubblici, non è un addebito. Claude Code e Codex non lo scrivono." +
      conCostoOggi.slice(0, 8).map((s) => `\n$${s.costo_usd!.toFixed(2)} · ${s.progetto}${s.titolo ? " · " + s.titolo.slice(0, 40) : ""}`).join("") +
      (conCostoOggi.length > 8 ? `\n… e altre ${conCostoOggi.length - 8}` : "")
  );

  function trascorso(ms: number) {
    const s = Math.max(0, Math.round((ora - ms) / 1000));
    if (s < 60) return `${s} s`;
    if (s < 3600) return `${Math.floor(s / 60)} min`;
    if (s < 86400) return `${Math.floor(s / 3600)} h ${String(Math.floor((s % 3600) / 60)).padStart(2, "0")}`;
    return `${Math.floor(s / 86400)} g`;
  }
  function token(s: Vista) {
    const t = s.token.input + s.token.output + s.token.cache_lettura + s.token.cache_scrittura;
    return t >= 1e6 ? `${(t / 1e6).toFixed(1)} M` : t >= 1e3 ? `${Math.round(t / 1e3)} k` : `${t}`;
  }
  // su cosa lavora: riassunto di Haiku, poi titolo, poi la richiesta tagliata (testo semplice, mai HTML)
  const suCosa = (s: Vista) =>
    s.su_cosa ?? s.titolo ?? (s.richiesta ? (s.richiesta.length > 60 ? s.richiesta.slice(0, 60).trimEnd() + "…" : s.richiesta) : null);
  const chiave = (s: Vista) => s.agente + ":" + s.id;
  const NOMI_APP: Record<string, string> = { Terminal: "Terminale", Code: "VS Code", Claude: "app Claude", Codex: "app Codex" };
  const nomeApp = (a: string) => NOMI_APP[a] ?? a;
  const appDesktop = (s: Vista) =>
    s.agente === "claude" && s.origine === "claude-desktop" ? "app Claude"
    : s.agente === "codex" && (s.origine ?? "").startsWith("Codex Desktop") ? "app Codex" : null;
  const etichettaAzione = (s: Vista) =>
    appDesktop(s) ? `Apri nell'${appDesktop(s)}` : s.posizione ? `Apri in ${nomeApp(s.posizione.app)}` : "Riprendi";

  const apriDettagli = (s: Vista) => (aperta = aperta === chiave(s) ? null : chiave(s));
  const dove = (s: Vista) => (schedaDi(s) ? "qui" : s.posizione ? nomeApp(s.posizione.app) : appDesktop(s));
  function vaiAScheda(id: number) { terminali?.mostra(id); vista = "terminale"; }
  const statoScheda = (t: Scheda) =>
    t.stato === "terminata" ? `codice ${t.codice}` : t.stato !== "vivo" ? "disconnessa"
    : (t.nascosta ? "nascosta · " : "") + (t.agente && t.programma ? (t.agente === "claude" ? "Claude" : "Codex")
      : t.fase === "comando" ? "comando in corso" : t.fase === "prompt" ? (t.codiceCmd ? `al prompt · codice ${t.codiceCmd}` : "al prompt") : "shell");
  // Clic su un agente: la sua scheda se gira qui; se è chiuso lo riprende in una scheda nuova;
  // se gira in un'altra app chiede se andarci o spostarlo qui (dopo averlo chiuso là).
  async function clicRiga(s: Vista) {
    if (inCorso) return;
    const qui = schedaDi(s);
    if (qui) return vaiAScheda(qui.id);
    // le conversazioni nate nelle app desktop si aprono nell'app; pi non si riprende da qui
    if (appDesktop(s) || s.agente === "pi" || (!s.posizione && !s.cartella)) return apri(s);
    if (!s.posizione) return riprendiQui(s);
    // il processo gira in una scheda di Crew Deck ma il collegamento con la conversazione è solo stimato: si va alla scheda
    const stessoTerminale = schede.find((t) => t.tty && t.tty === s.posizione!.tty);
    if (stessoTerminale) return vaiAScheda(stessoTerminale.id);
    const fuori = nomeApp(s.posizione.app);
    const scelta = await terminali?.scegli(`«${s.progetto}» lavora in ${fuori}.`, [
      { etichetta: "Sposta qui", valore: "sposta", tipo: "sec" },
      { etichetta: `Vai in ${fuori}`, valore: "vai" },
    ]);
    if (scelta === "vai") return apri(s);
    if (scelta !== "sposta") return;
    // si riprende solo quando la Plancia la vede chiusa: due copie della stessa conversazione si pestano i piedi
    const ora_ = sessioni.find((x) => chiave(x) === chiave(s));
    if (ora_?.posizione) {
      esito = { testo: `«${s.progetto}» è ancora aperta in ${fuori}: chiudila lì (per esempio con /exit), poi scegli di nuovo «Sposta qui».`, errore: true };
      clearTimeout(timerEsito);
      timerEsito = setTimeout(() => (esito = null), 9000);
      return;
    }
    await riprendiQui(s);
  }
  // una sola ripresa alla volta per conversazione: due copie dello stesso id si pestano i piedi
  async function riprendiQui(s: Vista) {
    if (inCorso || schedaDi(s)) return;
    inCorso = chiave(s);
    vista = "terminale";
    try { await terminali?.nuova(s.cartella ?? undefined, `riprendi:${s.agente}:${s.id}`, chiave(s)); }
    finally { inCorso = null; }
  }

  let esito = $state<{ testo: string; errore: boolean; annulla?: () => void } | null>(null);
  let inCorso = $state<string | null>(null);
  let timerEsito: ReturnType<typeof setTimeout> | undefined;

  // Chiudere toglie la riga dalla vista: i file della sessione restano e la si può sempre riprendere.
  async function chiudi(s: Vista, ripristina = false) {
    try {
      await invoke("chiudi_sessione", { agente: s.agente, id: s.id, ripristina });
      sessioni = sessioni.map((x) => (chiave(x) === chiave(s) ? { ...x, chiusa: !ripristina } : x));
      if (aperta === chiave(s)) aperta = null;
      esito = ripristina
        ? { testo: `${s.progetto}: di nuovo nella Plancia`, errore: false }
        : { testo: `${s.progetto}: sessione chiusa`, errore: false, annulla: () => chiudi(s, true) };
    } catch (e) {
      esito = { testo: String(e), errore: true };
    }
    clearTimeout(timerEsito);
    timerEsito = setTimeout(() => (esito = null), 6000);
  }

  async function apri(s: Vista) {
    inCorso = chiave(s);
    try {
      const testo = await invoke<string>("apri_sessione", { agente: s.agente, id: s.id });
      esito = { testo, errore: false };
    } catch (e) {
      esito = { testo: String(e), errore: true };
    } finally {
      inCorso = null;
      clearTimeout(timerEsito);
      timerEsito = setTimeout(() => (esito = null), 5000);
    }
  }

  // null: Claude Code assente o già attivo, o rimandato da chi usa l'app
  let hookAttese = $state<boolean | null>(null);
  let hookRimandato = $state(localStorage.getItem("hook-attese-rimandato") === "1");
  async function attivaHook() {
    try {
      esito = { testo: await invoke<string>("attiva_hook_attese"), errore: false };
      hookAttese = true;
    } catch (e) {
      esito = { testo: String(e), errore: true };
    }
    clearTimeout(timerEsito);
    timerEsito = setTimeout(() => (esito = null), 6000);
  }

  // riassunti automatici: il testo delle sessioni va a Claude, quindi si parte spenti e si chiede una volta
  const leggiRiassunti = (): boolean | null => {
    try { const v = localStorage.getItem("crewdeck.riassunti"); return v === null ? null : v === "1"; } catch { return null; }
  };
  let riassunti = $state<boolean | null>(leggiRiassunti());
  async function scegliRiassunti(acceso: boolean) {
    // l'interruttore cambia solo se il backend ha preso la scelta: mai uno stato diverso da quello vero
    if ("__TAURI_INTERNALS__" in window) {
      try { await invoke("imposta_riassunti", { acceso }); } catch (e) { esito = { testo: String(e), errore: true }; return; }
    }
    riassunti = acceso;
    try { localStorage.setItem("crewdeck.riassunti", acceso ? "1" : "0"); } catch {}
  }

  onMount(() => {
    // il backend parte sempre con i riassunti spenti: si rimanda la scelta salvata
    if (riassunti !== null && "__TAURI_INTERNALS__" in window) invoke("imposta_riassunti", { acceso: riassunti }).catch(() => {});
    // anteprima nel browser (senza Tauri): legge un file di esempio
    if (!("__TAURI_INTERNALS__" in window)) {
      fetch("/anteprima.json").then((r) => r.json()).then((v) => { sessioni = v; caricato = true; }).catch(() => (caricato = true));
      const t = setInterval(() => (ora = Date.now()), 1000);
      return () => clearInterval(t);
    }
    invoke<boolean | null>("hook_attese").then((v) => (hookAttese = v)).catch(() => {});
    invoke<Vista[]>("sessioni").then((v) => { sessioni = v; caricato = true; }).catch(() => (caricato = true));
    const stop = listen<Vista[]>("sessioni", (e) => { sessioni = e.payload; caricato = true; });
    const t = setInterval(() => (ora = Date.now()), 1000);
    return () => { stop.then((f) => f()); clearInterval(t); };
  });
</script>

<div class="app">
  <header class="barra">
    <div class="marchio">
      <svg class="barca" class:naviga viewBox="0 0 28 22" aria-hidden="true">
        <path class="vela" d="M13 2v13H5z" />
        <path class="fiocco" d="M14.6 4.5V15h6z" />
        <path class="scafo" d="M3 16.5h22l-2.6 3.2H5.6z" />
      </svg>
      <span class="nome">Crew Deck</span>
    </div>

    <nav class="sezioni" aria-label="Sezioni">
      <button aria-current={vista === "terminale"} onclick={() => (vista = "terminale")}>Terminale</button>
      <button aria-current={vista === "carteggio"} onclick={() => (vista = "carteggio")}>Carteggio</button>
      <button aria-current={vista === "debriefing"} onclick={() => (vista = "debriefing")}>Debriefing</button>
    </nav>


    <div class="destra">
      <span class="costo" title={dettaglioCosti}>stimato oggi <strong>${costoOggi.toFixed(2)}</strong></span>
      <button class="interruttore" aria-pressed={riassunti === true} onclick={() => scegliRiassunti(riassunti !== true)}
        title="Il testo delle sessioni va a Claude (modello Haiku) per scrivere le righe riassunte">Riassunti automatici</button>
      <button class="interruttore" aria-pressed={automatiche} onclick={() => (automatiche = !automatiche)}
        title="Sessioni avviate da altri programmi (graphify, Floorplan, script)">Automatiche</button>
    </div>
  </header>

  <div class="corpo">
  <aside class="plancia" style="width: min({larghezza}px, 60vw)" aria-label="Plancia">
    <div class="scorre">

    <div class="sottobarra">
    <button class="nuovo" title="Nuovo agente: scegli la cartella e cosa avviare (⌥ clic: solo terminale nella stessa cartella)" onclick={(e) => { vista = "terminale"; terminali?.nuovaChiedendo(e); }}>+ Nuovo</button>
    <div class="filtri" role="tablist" aria-label="Filtra per stato">
      <button role="tab" aria-selected={filtro === "attivi"} onclick={() => (filtro = "attivi")}>
        Attivi <span class="n">{conta.aspetta + conta.lavora + conta.finito}</span>
      </button>
      {#each SEZIONI as sez}
        <button role="tab" class={sez.stato} aria-selected={filtro === sez.stato} onclick={() => (filtro = sez.stato)}>
          {sez.filtro} <span class="n">{conta[sez.stato]}</span>
        </button>
      {/each}
    </div>

    </div>
    {#if riassunti === null}
      <div class="invito">
        <p>Vuoi le righe riassunte? Il testo delle sessioni va a Claude con il tuo abbonamento.</p>
        <button class="sec" onclick={() => scegliRiassunti(false)}>No</button>
        <button class="pri" onclick={() => scegliRiassunti(true)}>Sì</button>
      </div>
    {/if}
    {#if hookAttese === false && !hookRimandato}
      <div class="invito">
        <p>Claude Code scrive le sue domande nel registro solo dopo la tua risposta: per vedere subito chi ti aspetta, attiva l'avviso di Crew Deck nelle impostazioni di Claude Code (ne faccio prima una copia).</p>
        <button class="pri" onclick={attivaHook}>Attiva</button>
        <button class="sec" onclick={() => { hookRimandato = true; localStorage.setItem("hook-attese-rimandato", "1"); }}>Non ora</button>
      </div>
    {/if}
    {#if !caricato}
      <div class="scheletro">{#each [1, 2, 3] as _}<div class="riga-s"></div>{/each}</div>
    {:else if gruppi.length === 0}
      <div class="vuoto">
        <svg viewBox="0 0 28 22" aria-hidden="true"><path class="vela" d="M13 2v13H5z" /><path class="scafo" d="M3 16.5h22l-2.6 3.2H5.6z" /></svg>
        <p class="t">Nessuno in mare</p>
        <p>Quando apri una sessione di Claude Code, Codex o pi, compare qui da sola.</p>
      </div>
    {/if}

    {#each gruppi as g (g.sezione)}
      <section class="sezione" class:aspetta={g.aspetta}>
        <h2 title={g.sezione.replace(/^\/Users\/[^/]+/, "~")}>
          <span class="nome-sezione">{g.nome}</span> <span>{g.agenti.length + g.shell.length}</span>
          <button class="piu-sezione" title="Nuovo agente in questa sezione" aria-label={`Nuovo agente in ${g.nome}`}
            onclick={async () => { const c = await terminali?.scegli(`Cosa avvio in «${g.nome}»?`, [{ etichetta: "Solo terminale", valore: "shell", tipo: "sec" }, { etichetta: "Codex", valore: "codex" }, { etichetta: "Claude", valore: "claude" }]); if (c) { vista = "terminale"; terminali?.nuova(g.sezione, c === "shell" ? undefined : c); } }}>+</button>
        </h2>
        <ul>
          {#each (espansi[g.sezione] ? g.agenti : g.agenti.slice(0, LIMITE)) as s (chiave(s))}
            <li class={s.stato} class:aperta={aperta === chiave(s)} class:compatta={compatta(s.stato) && aperta !== chiave(s)}>
              <button class="riga" onclick={() => clicRiga(s)} title={schedaDi(s) ? "Vai alla sua scheda" : s.posizione || appDesktop(s) ? "Vai dove lavora, o spostalo qui" : "Riprendi in una scheda di Crew Deck"}>
                <span class="ico"><Icona stato={s.stato} /></span>
                <span class="principale">
                  <span class="r1">
                    <span class="progetto" title={s.cartella?.replace(/^\/Users\/[^/]+/, "~") ?? ""}>{s.progetto}</span>
                    {#if suCosa(s)}<span class="titolo" class:riassunto={!!s.su_cosa}>{suCosa(s)}</span>{/if}
                  </span>
                  <span class="azione">
                    {s.azione}{#if s.stimato}<span class="stima">stima</span>{/if}
                  </span>
                  {#if s.richiesta}<span class="richiesta">{s.richiesta}</span>{/if}
                  {#if s.esito}<span class="esito-riga">{s.esito}</span>{/if}
                </span>
                <span class="lato">
                  <span class="tempo">{trascorso(s.da_quando)}{#if dove(s)}<span class="dove" class:qui={!!schedaDi(s)} title={s.posizione?.tty ?? ""}>{" · "}{dove(s) === "qui" ? "qui" : `in ${dove(s)}`}</span>{/if}</span>
                  <span class="etichette">
                    <span class="agente {s.agente}">{AGENTI[s.agente]}</span>
                    {#if appDesktop(s)}<span class="ruolo desk">app</span>{/if}
                    <span class="ruolo" title={RUOLI_SPIEGA[s.ruolo] ?? ""}>{RUOLI[s.ruolo] ?? s.ruolo}</span>
                  </span>
                  <span class="numeri">{token(s)} tok{#if s.costo_usd != null}{" · "}<span title="Costo stimato a listino: lo calcola pi dai prezzi pubblici, non è un addebito">stimato ${s.costo_usd.toFixed(2)}</span>{/if}</span>
                </span>
              </button>
              <button class="vai" class:viva={!!s.posizione || !!appDesktop(s)} disabled={inCorso === chiave(s) || (!s.posizione && !appDesktop(s) && !s.cartella)}
                onclick={() => (schedaDi(s) || (!s.posizione && !appDesktop(s)) ? clicRiga(s) : apri(s))} aria-label={schedaDi(s) ? "Vai alla scheda" : etichettaAzione(s)} title={schedaDi(s) ? "Vai alla sua scheda" : appDesktop(s) ? `Apre la conversazione nell'${appDesktop(s)}` : s.posizione ? "Porta in primo piano la scheda dove gira" : "Riprende la conversazione in una scheda di Crew Deck"}>
                {#if s.posizione || appDesktop(s)}
                  <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M6 3h7v7M13 3L6.5 9.5M11 9.5V13H3V5h3.5" /></svg>
                {:else}
                  <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M3 8a5 5 0 1 0 1.5-3.5M3 2.5V5h2.5" /></svg>
                {/if}
                <span class="vai-testo">{inCorso === chiave(s) ? "…" : etichettaAzione(s)}</span>
              </button>
              <button class="info" aria-expanded={aperta === chiave(s)} onclick={() => apriDettagli(s)} title="Dettagli" aria-label={`Dettagli di ${s.progetto}`}>
                <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M4 6l4 4 4-4" /></svg>
              </button>
              {#if !s.posizione && s.stato !== "lavora" && s.stato !== "aspetta"}
                <button class="chiudi" onclick={() => chiudi(s)} title="Chiudi: toglie la sessione dalla Plancia. I file restano e puoi sempre riprenderla." aria-label={`Chiudi la sessione ${s.progetto}`}>
                  <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M4 4l8 8M12 4l-8 8" /></svg>
                </button>
              {:else}
                <span class="chiudi-vuoto"></span>
              {/if}
              {#if aperta === chiave(s)}
                <dl class="dettagli">
                  <div><dt>Cartella</dt><dd class="mono">{s.cartella ?? "sconosciuta"}</dd></div>
                  <div class="largo"><dt>Ultima richiesta</dt><dd class="clamp">{s.richiesta ?? "nessuna"}</dd></div>
                  {#if s.ultima_risposta}<div class="largo"><dt>Ultima risposta</dt><dd class="clamp">{s.ultima_risposta.replace(/\*\*(.+?)\*\*/g, "$1").replace(/`([^`]+)`/g, "$1")}</dd></div>{/if}
                  <div><dt>Modello</dt><dd>{s.modello ?? "?"}</dd></div>
                  <div><dt>Richieste</dt><dd>{s.n_richieste}</dd></div>
                  <div><dt>Token</dt><dd class="mono">in {s.token.input} · out {s.token.output} · cache {s.token.cache_lettura}/{s.token.cache_scrittura}</dd></div>
                  {#if s.errori}<div><dt>Errori</dt><dd class="err">{s.errori}</dd></div>{/if}
                  <div><dt>Origine</dt><dd>{s.origine ?? AGENTI[s.agente]}{s.automatica ? " · automatica" : ""}</dd></div>
                  <div><dt>Dove gira</dt><dd>{s.posizione ? `${nomeApp(s.posizione.app)}${s.posizione.tty ? " · " + s.posizione.tty.replace("/dev/", "") : ""}${s.posizione.incerta ? " · collegamento stimato" : ""}` : s.ultima_app ? `chiusa (ultima volta in ${nomeApp(s.ultima_app)})` : "chiusa"}</dd></div>
                  <div><dt>Sessione</dt><dd class="mono">{s.id}</dd></div>
                  {#if s.posizione}<div><dt>Prossima richiesta</dt><dd><button class="link" onclick={() => scriviA(s)}>Scrivi a questa sessione →</button></dd></div>{/if}
                </dl>
              {/if}
            </li>
          {/each}
        </ul>
        {#if g.agenti.length > LIMITE}
          <button class="altri" onclick={() => (espansi[g.sezione] = !espansi[g.sezione])}>
            {espansi[g.sezione] ? "Mostra meno" : `Mostra altri ${g.agenti.length - LIMITE}`}
          </button>
        {/if}
        {#if g.shell.length}
          <ul class="shell">
            {#each g.shell as t (t.id)}
              <li><button class="voce" aria-current={vista === "terminale" && t.id === schedaAttiva} title={t.cartella} onclick={() => vaiAScheda(t.id)}>
                <span class="pt {t.stato}" aria-hidden="true"></span><span class="voce-nome">{etichetta(t)}</span>
                <span class="voce-stato" class:errore={t.fase === "prompt" && !!t.codiceCmd}>{statoScheda(t)}</span>
              </button></li>
            {/each}
          </ul>
        {/if}
      </section>
    {/each}
    {#if chiuse.length}
      <section class="chiuse">
        <button class="altri" onclick={() => (mostraChiuse = !mostraChiuse)}>
          {mostraChiuse ? "Nascondi le sessioni chiuse" : `Mostra chiuse (${chiuse.length})`}
        </button>
        {#if mostraChiuse}
          <ul>
            {#each chiuse as s (chiave(s))}
              <li class="riga-chiusa">
                <span class="ico"><Icona stato="inattivo" /></span>
                <span class="progetto">{s.progetto}</span>
                {#if s.titolo}<span class="titolo">{s.titolo}</span>{/if}
                <span class="spazio"></span>
                <span class="tempo">{trascorso(s.ultima_attivita)}</span>
                <span class="agente {s.agente}">{AGENTI[s.agente]}</span>
                <button class="vai" onclick={() => chiudi(s, true)} title="Rimette la sessione nella Plancia">
                  <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M3 8a5 5 0 1 0 1.5-3.5M3 2.5V5h2.5" /></svg>
                  Ripristina
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </section>
    {/if}
    </div>
  </aside>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div class="maniglia" role="separator" tabindex="0" aria-orientation="vertical" aria-label="Larghezza della Plancia" aria-valuenow={larghezza} aria-valuemin={260}
    onpointerdown={trascina} onkeydown={(e) => { if (e.key === "ArrowLeft" || e.key === "ArrowRight") { e.preventDefault(); larghezza = Math.min(Math.max(larghezza + (e.key === "ArrowLeft" ? -20 : 20), 260), Math.round(window.innerWidth * 0.6)); } }}></div>
  <div class="centro">
  <Terminali bind:this={terminali} bind:schede bind:attiva={schedaAttiva} visibile={vista === "terminale"} sezione={sezioneAttiva} />
  {#if vista === "carteggio"}
    <Carteggio sessioni={umane} bind:destinazione />
  {:else if vista === "debriefing"}
    <Debriefing />
  {/if}
  </div>
  </div>

  {#if esito}
    <div class="esito" class:errore={esito.errore} role="status">
      {esito.testo}
      {#if esito.annulla}<button class="annulla" onclick={() => { const f = esito?.annulla; esito = null; f?.(); }}>Annulla</button>{/if}
    </div>
  {/if}
</div>

<style>
  :global(:root) {
    color-scheme: dark light;
    /* grafite calda, tinta verso la tela delle vele */
    --bg: oklch(0.175 0.006 70);
    --pannello: oklch(0.205 0.007 70);
    --riga-hover: oklch(0.235 0.008 70);
    --bordo: oklch(0.29 0.008 70);
    --testo: oklch(0.94 0.008 80);
    --testo-2: oklch(0.74 0.01 75);
    --testo-3: oklch(0.58 0.01 75);
    --c-aspetta: oklch(0.7 0.18 38);
    --c-lavora: oklch(0.8 0.1 210);
    --c-finito: oklch(0.79 0.13 152);
    --c-inattivo: oklch(0.6 0.01 75);
    --tinta-aspetta: oklch(0.7 0.18 38 / 0.1);
    --tela: oklch(0.95 0.02 85);
    --raggio: 8px;
    --mono: ui-monospace, "SF Mono", "JetBrains Mono", Menlo, monospace;
  }
  @media (prefers-color-scheme: light) {
    :global(:root) {
      --bg: oklch(0.975 0.004 80);
      --pannello: oklch(0.955 0.005 80);
      --riga-hover: oklch(0.935 0.006 80);
      --bordo: oklch(0.88 0.006 80);
      --testo: oklch(0.22 0.01 70);
      --testo-2: oklch(0.42 0.01 70);
      --testo-3: oklch(0.55 0.01 70);
      --c-aspetta: oklch(0.6 0.19 36);
      --c-lavora: oklch(0.55 0.11 220);
      --c-finito: oklch(0.56 0.13 152);
      --c-inattivo: oklch(0.6 0.01 70);
      --tinta-aspetta: oklch(0.6 0.19 36 / 0.08);
      --tela: oklch(0.3 0.02 70);
    }
  }
  :global(body) {
    margin: 0; background: var(--bg); color: var(--testo);
    font: 13px/1.45 -apple-system, BlinkMacSystemFont, "Segoe UI", system-ui, sans-serif;
    -webkit-font-smoothing: antialiased;
  }
  :global(button) { font: inherit; color: inherit; }

  .app { height: 100vh; display: flex; flex-direction: column; }
  .corpo { flex: 1; min-height: 0; display: flex; }
  .centro { flex: 1; min-width: 0; display: flex; flex-direction: column; overflow: auto; }
  .centro > :global(:not(.terminali)) { flex-shrink: 0; }
  .plancia { flex-shrink: 0; display: flex; flex-direction: column; min-width: 0; background: var(--pannello); container-type: inline-size; }
  .plancia .scorre { flex: 1; min-height: 0; overflow-y: auto; padding-bottom: 16px; }
  .maniglia { user-select: none; touch-action: none; width: 9px; margin-left: -4px; margin-right: -5px; background-clip: content-box; flex-shrink: 0; cursor: col-resize; z-index: 1; border-left: 1px solid var(--bordo); }
  .maniglia:hover { background: var(--bordo); }
  .info { width: 28px; height: 28px; margin: 10px 4px 0 -8px; display: inline-flex; align-items: center; justify-content: center; border: 0; background: transparent; color: var(--testo-3); border-radius: 6px; cursor: pointer; }
  .info svg { width: 12px; height: 12px; fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; transition: transform 150ms; }
  .info[aria-expanded="true"] svg { transform: rotate(180deg); }
  .info:hover { color: var(--testo); background: var(--riga-hover); }
  li.compatta .info { margin-top: 6px; }
  .titolo-lato { display: flex; align-items: center; gap: 8px; padding: 6px 14px; font-size: 11px; letter-spacing: 0.06em; text-transform: uppercase; color: var(--testo-3); }
  .piu-lato { margin-left: auto; border: 0; background: transparent; color: var(--testo-2); cursor: pointer; font-size: 15px; padding: 0 4px; }
  .piu-lato:hover { color: var(--testo); }
  .voce { width: 100%; display: flex; align-items: center; gap: 8px; border: 0; background: transparent; padding: 5px 14px; cursor: pointer; text-align: left; color: var(--testo-2); }
  .voce:hover, .voce[aria-current="true"] { background: var(--riga-hover); color: var(--testo); }
  .voce.aspetta { color: var(--testo); }
  .voce-nome { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .voce-stato { font-size: 11.5px; color: var(--testo-3); white-space: nowrap; }
  .voce.aspetta .voce-stato { color: var(--c-aspetta); }
  .ico-lato { display: inline-flex; width: 14px; }
  .pt { width: 7px; height: 7px; border-radius: 50%; background: var(--testo-3); margin: 0 3px; }
  .pt.vivo { background: oklch(0.72 0.12 150); }
  .pt.errore { background: oklch(0.65 0.17 30); }
  .nessuno { padding: 5px 14px; color: var(--testo-3); }

  /* barra */
  .barra {
    position: sticky; top: 0; z-index: 2; display: flex; align-items: center; gap: 16px;
    height: 48px; padding: 0 16px; background: var(--pannello); border-bottom: 1px solid var(--bordo);
  }
  .marchio { display: flex; align-items: center; gap: 8px; }
  .nome { font-weight: 600; font-size: 13px; letter-spacing: 0.01em; }
  .barca { width: 22px; height: 18px; }
  .barca .vela { fill: var(--tela); }
  .barca .fiocco { fill: var(--tela); opacity: 0.55; }
  .barca .scafo { fill: var(--c-aspetta); }
  .barca .vela, .barca .fiocco { transform-origin: 13px 15px; transition: transform 400ms cubic-bezier(0.22, 1, 0.36, 1), opacity 400ms; }
  .barca:not(.naviga) .vela, .barca:not(.naviga) .fiocco { transform: scaleY(0.4); opacity: 0.35; }
  .barca.naviga { animation: beccheggio 3s ease-in-out infinite; transform-origin: 14px 20px; }
  @keyframes beccheggio { 0%, 100% { transform: rotate(-2.5deg); } 50% { transform: rotate(2.5deg); } }

  .sezioni { display: flex; gap: 2px; }
  .sezioni button {
    border: 0; background: transparent; color: var(--testo-2); padding: 6px 10px; border-radius: 6px; cursor: pointer;
    position: relative; transition: color 150ms, background 150ms;
  }
  .sezioni button:hover { color: var(--testo); }
  .sezioni button[aria-current="true"] { color: var(--testo); background: var(--riga-hover); }
  .pallino { position: absolute; top: 5px; right: 3px; width: 6px; height: 6px; border-radius: 50%; background: var(--c-aspetta); }
  .link { border: 0; background: transparent; color: var(--c-lavora); padding: 0; cursor: pointer; font: inherit; }
  .link:hover { text-decoration: underline; }
  .filtri { display: flex; gap: 2px; padding: 3px; background: var(--bg); border: 1px solid var(--bordo); border-radius: 9px; }
  .filtri button {
    border: 0; background: transparent; padding: 4px 10px; border-radius: 6px; cursor: pointer;
    color: var(--testo-2); display: flex; gap: 6px; align-items: center; transition: background 150ms, color 150ms;
  }
  .filtri button:hover { color: var(--testo); }
  .filtri button[aria-selected="true"] { background: var(--riga-hover); color: var(--testo); }
  .filtri .n { font-variant-numeric: tabular-nums; color: var(--testo-3); font-size: 12px; }
  .filtri button.aspetta .n { color: var(--c-aspetta); font-weight: 600; }

  .destra { margin-left: auto; display: flex; align-items: center; gap: 12px; }
  .costo { color: var(--testo-3); font-variant-numeric: tabular-nums; }
  .costo strong { color: var(--testo); font-weight: 600; }
  .interruttore {
    border: 1px solid var(--bordo); background: transparent; padding: 4px 10px; border-radius: 6px;
    color: var(--testo-2); cursor: pointer; transition: background 150ms, color 150ms;
  }
  .interruttore:hover { color: var(--testo); }
  .interruttore[aria-pressed="true"] { background: var(--riga-hover); color: var(--testo); }
  button:focus-visible { outline: 2px solid var(--c-lavora); outline-offset: 1px; }

  /* elenco */
  section { margin-top: 14px; }
  h2 {
    margin: 0 0 4px; padding: 0 20px; font-size: 11px; font-weight: 600; letter-spacing: 0.06em;
    text-transform: uppercase; color: var(--testo-3); display: flex; gap: 8px;
  }
  h2 span { font-variant-numeric: tabular-nums; }
  ul { list-style: none; margin: 0; padding: 0; }
  li { border-top: 1px solid var(--bordo); display: grid; grid-template-columns: minmax(0, 1fr) auto auto auto; align-items: start; }
  li > .dettagli { grid-column: 1 / -1; }
  .vai {
    margin: 10px 16px 0 0; display: inline-flex; align-items: center; gap: 6px; white-space: nowrap;
    border: 1px solid var(--bordo); background: transparent; color: var(--testo-2); border-radius: 6px;
    padding: 4px 10px; cursor: pointer; font-size: 12px; width: 156px; justify-content: flex-start; transition: background 150ms, color 150ms, border-color 150ms;
  }
  .vai svg { width: 13px; height: 13px; fill: none; stroke: currentColor; stroke-width: 1.5; stroke-linecap: round; stroke-linejoin: round; }
  .vai:hover:not(:disabled) { background: var(--riga-hover); color: var(--testo); }
  .vai.viva { color: var(--testo); }
  li.aspetta .vai.viva { border-color: var(--c-aspetta); color: var(--c-aspetta); }
  li.aspetta .vai.viva:hover { background: var(--tinta-aspetta); }
  .vai:disabled { opacity: 0.45; cursor: default; }
  .dove { color: var(--testo-3); }
  .chiudi, .chiudi-vuoto { width: 28px; height: 28px; margin: 10px 12px 0 -10px; }
  li.compatta .chiudi, li.compatta .chiudi-vuoto { margin-top: 6px; }
  .chiudi {
    display: inline-flex; align-items: center; justify-content: center; border: 1px solid transparent; background: transparent;
    color: var(--testo-3); border-radius: 6px; cursor: pointer; transition: background 150ms, color 150ms, border-color 150ms;
  }
  .chiudi svg { width: 12px; height: 12px; fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; }
  .chiudi:hover { color: var(--testo); background: var(--riga-hover); border-color: var(--bordo); }
  li.riga-chiusa { display: flex; align-items: center; gap: 10px; padding: 6px 12px 6px 16px; }
  li.riga-chiusa .ico { width: 28px; flex: none; }
  li.riga-chiusa .titolo { min-width: 0; }
  li.riga-chiusa .spazio { flex: 1; }
  li.riga-chiusa .vai { margin: 0 34px 0 0; }
  .sottobarra { padding: 10px 12px 0; display: flex; }
  .filtri button { white-space: nowrap; }
  section.chiuse { margin-top: 18px; }
  section.chiuse ul { margin-top: 6px; opacity: 0.8; }
  .annulla { margin-left: 12px; border: 0; background: transparent; color: var(--c-lavora); cursor: pointer; font: inherit; font-weight: 600; padding: 0; }
  /* righe compatte: chi ha finito o è in porto occupa una riga sola */
  li.compatta .riga { padding-top: 7px; padding-bottom: 7px; align-items: center; }
  li.compatta .principale { flex-direction: row; gap: 10px; align-items: baseline; }
  li.compatta .azione, li.compatta .richiesta, li.compatta .numeri { display: none; }
  li.compatta .esito-riga { flex: 1 1 0; }
  li.compatta .lato { grid-auto-flow: column; align-items: center; gap: 8px; }
  li.compatta .vai { margin-top: 6px; }
  .altri {
    margin: 6px 20px 0; border: 0; background: transparent; color: var(--testo-3); cursor: pointer; padding: 4px 0;
    font-size: 12px;
  }
  .altri:hover { color: var(--testo); }
  .esito {
    position: fixed; left: 50%; bottom: 18px; transform: translateX(-50%); max-width: min(560px, calc(100vw - 32px));
    padding: 8px 14px; border-radius: 8px; background: var(--pannello); border: 1px solid var(--bordo);
    color: var(--testo); box-shadow: 0 6px 24px oklch(0 0 0 / 0.25); animation: apri 200ms cubic-bezier(0.22, 1, 0.36, 1);
  }
  .invito {
    display: flex; gap: 10px; align-items: center; margin: 8px 16px; padding: 10px 14px; border-radius: 8px;
    background: var(--tinta-aspetta); border: 1px solid var(--bordo);
  }
  .invito p { margin: 0; flex: 1; color: var(--testo-2); }
  .invito button { border-radius: 6px; padding: 6px 12px; cursor: pointer; white-space: nowrap; }
  .invito .pri { background: var(--testo); color: var(--bg); border: 1px solid var(--testo); font-weight: 600; }
  .invito .sec { background: transparent; color: var(--testo-2); border: 1px solid var(--bordo); }
  .esito.errore { border-color: var(--c-aspetta); }
  li:last-child { border-bottom: 1px solid var(--bordo); }
  li.aspetta { background: var(--tinta-aspetta); }
  .nome-sezione { color: var(--testo-2); text-transform: none; letter-spacing: 0; font-size: 12.5px; }
  section.aspetta h2 { color: var(--c-aspetta); }
  .piu-sezione { margin-left: auto; border: 0; background: transparent; color: var(--testo-3); cursor: pointer; font-size: 14px; padding: 0 6px; line-height: 1; }
  .piu-sezione:hover { color: var(--testo); }
  ul.shell li { border: 0; display: block; }
  .voce-stato.errore { color: var(--c-aspetta); }
  .dove.qui { color: var(--c-finito); }
  .nuovo { margin-left: 8px; border: 1px solid var(--bordo); background: transparent; color: var(--testo); border-radius: 6px; padding: 4px 10px; cursor: pointer; white-space: nowrap; }
  .nuovo:hover { background: var(--riga-hover); }
  .sottobarra { align-items: flex-start; }

  .riga {
    width: 100%; min-width: 0; display: grid; grid-template-columns: 28px minmax(0, 1fr) max-content; grid-template-rows: auto; gap: 12px;
    align-items: start; padding: 10px 12px 10px 16px; border: 0; background: transparent; text-align: left;
    cursor: pointer; transition: background 150ms;
  }
  .riga:hover { background: var(--riga-hover); }
  .ico { display: flex; justify-content: center; padding-top: 1px; }
  .principale { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  .r1 { display: flex; gap: 8px; align-items: baseline; min-width: 0; flex-shrink: 0; max-width: 100%; }
  .progetto { font-weight: 600; font-size: 13.5px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; flex-shrink: 0; max-width: 60%; }
  .principale { overflow: hidden; }
  .titolo { color: var(--testo-3); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .azione { color: var(--testo); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  li.inattivo .azione, li.finito .azione { color: var(--testo-2); }
  .stima {
    margin-left: 8px; font-size: 11px; color: var(--testo-3); border: 1px solid var(--bordo);
    border-radius: 4px; padding: 0 5px;
  }
  .richiesta { color: var(--testo-3); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; font-size: 12.5px; }
  .richiesta::before { content: "↳ "; opacity: 0.7; }
  .titolo.riassunto { color: var(--testo-2); }
  .esito-riga { color: var(--testo-2); font-size: 12.5px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; min-width: 0; }
  li.compatta .esito-riga { color: var(--testo-3); }

  .lato { display: grid; justify-items: end; align-content: start; gap: 4px; }
  .tempo { font-variant-numeric: tabular-nums; color: var(--testo-2); font-size: 12px; }
  .etichette { display: flex; gap: 4px; align-items: center; flex-wrap: nowrap; height: 20px; }
  .agente, .ruolo {
    font-size: 11px; padding: 1px 7px; border-radius: 4px; border: 1px solid var(--bordo); color: var(--testo-2);
    white-space: nowrap;
  }
  .agente::before { content: ""; display: inline-block; width: 6px; height: 6px; border-radius: 50%; margin-right: 5px; vertical-align: 1px; }
  .agente.claude::before { background: oklch(0.7 0.13 45); }
  .agente.codex::before { background: oklch(0.85 0.01 80); }
  .agente.pi::before { background: oklch(0.72 0.12 290); }
  .numeri { font-size: 11.5px; color: var(--testo-3); font-variant-numeric: tabular-nums; }

  .dettagli {
    margin: 0; padding: 4px 20px 14px 56px; display: grid; grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
    gap: 8px 24px; animation: apri 200ms cubic-bezier(0.22, 1, 0.36, 1);
  }
  .dettagli div { min-width: 0; }
  .dettagli .largo { grid-column: 1 / -1; }
  .dettagli .clamp { white-space: pre-wrap; display: -webkit-box; -webkit-line-clamp: 4; line-clamp: 4; -webkit-box-orient: vertical; overflow: hidden; }
  .dettagli dt { font-size: 11px; color: var(--testo-3); text-transform: uppercase; letter-spacing: 0.05em; }
  .dettagli dd { margin: 2px 0 0; color: var(--testo-2); overflow-wrap: anywhere; }
  .dettagli .mono { font-family: var(--mono); font-size: 12px; }
  .dettagli .err { color: var(--c-aspetta); }
  @keyframes apri { from { opacity: 0; transform: translateY(-4px); } }

  .vuoto { text-align: center; margin: 18vh auto 0; max-width: 340px; color: var(--testo-3); }
  .vuoto svg { width: 44px; height: 36px; opacity: 0.5; }
  .vuoto .vela { fill: var(--testo-3); }
  .vuoto .scafo { fill: var(--testo-3); }
  .vuoto .t { color: var(--testo); font-weight: 600; font-size: 14px; margin: 10px 0 4px; }
  .vuoto p { margin: 0; }

  .scheletro { padding: 20px; display: grid; gap: 10px; }
  .riga-s { height: 52px; border-radius: var(--raggio); background: var(--pannello); animation: pulsa 1.4s ease-in-out infinite; }
  @keyframes pulsa { 50% { opacity: 0.5; } }

  /* colonna stretta: i dati a destra vanno sotto, il pulsante «Apri» resta solo icona */
  @container (max-width: 640px) {
    .riga { grid-template-columns: 28px minmax(0, 1fr); }
    .riga .lato { grid-column: 2; display: flex; flex-wrap: wrap; justify-content: start; align-items: center; gap: 4px 8px; }
    .vai { width: auto; padding: 4px 7px; margin-right: 8px; }
    .tempo { white-space: nowrap; }
    .vai-testo { display: none; }
    li.compatta .principale { flex-direction: column; gap: 2px; }
    .dettagli { padding-left: 20px; }
    .filtri { flex-wrap: wrap; }
  }
  @media (max-width: 720px) {
    .filtri button:not([aria-selected="true"]):not(.aspetta) { display: none; }
    .costo { display: none; }
  }
  @media (prefers-reduced-motion: reduce) {
    .barca.naviga { animation: none; }
  }
</style>
