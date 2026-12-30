# TV Tray: telecomando per TV LG webOS dalla barra di Windows

🇬🇧 [English](README.md) · 🇮🇹 Italiano

Piccola app per Windows che vive nella barra delle applicazioni, accanto all'orologio, e fa da
**telecomando LG per Windows 10 e 11**. Controlla una **TV LG webOS** sulla stessa rete:
telecomando, volume, ingressi, app, messaggi a schermo, screenshot e invio di immagini, e
accende la TV con **Wake-on-LAN**.

Funziona senza Developer Mode, senza account LG ThinQ e senza installare nulla sulla TV.
Usa il protocollo di controllo locale della TV (SSAP, porta 3001).

> Provata su una TV LG con webOS 25. Su altri modelli e versioni il comportamento non è verificato.

<p align="center">
  <img src="docs/img/demo-it.gif" alt="Demo animata sul desktop di Windows: passaggio da una TV salvata all’altra dal titolo del pannello, poi le schermate Tasti, Mouse, Numeri e Impostazioni" width="720">
</p>

<table>
  <tr>
    <td align="center" valign="top" width="25%">
      <img src="docs/img/panel-it.png" alt="Modalità Tasti" width="200"><br>
      <b>Tasti</b><br>
      <sub>Croce direzionale, volume, ingressi e app, con Menu, Home, Indietro ed Esci.</sub>
    </td>
    <td align="center" valign="top" width="25%">
      <img src="docs/img/mouse-it.png" alt="Modalità Mouse" width="200"><br>
      <b>Mouse</b><br>
      <sub>Clicca il riquadro per bloccare il cursore e usarlo da trackpad. Esc lo rilascia.</sub>
    </td>
    <td align="center" valign="top" width="25%">
      <img src="docs/img/numbers-it.png" alt="Tastierino numerico" width="200"><br>
      <b>Numeri</b><br>
      <sub>Cifre, canale su e giù, OK, elenco canali e trattino per scegliere un canale col numero.</sub>
    </td>
    <td align="center" valign="top" width="25%">
      <img src="docs/img/settings-it.png" alt="Impostazioni" width="200"><br>
      <b>Impostazioni</b><br>
      <sub>Nome e indirizzo della TV, lingua, avvio con Windows e collegamento.</sub>
    </td>
  </tr>
</table>

<sub>Immagini illustrative: il desktop è un mock-up e indirizzo IP e MAC sono valori di esempio.</sub>

## Cosa fa

- **Accensione e spegnimento:** spegne la TV; la accende con Wake-on-LAN (il MAC viene rilevato
  da solo la prima volta che la spegni dal pannello).
- **Audio:** volume su e giù, muto.
- **Ingressi e app:** cambia ingresso (HDMI…), avvia le app installate.
- **Telecomando:** croce direzionale con OK, Menu, Home, Indietro, Esci. In modalità *Mouse* clicca
  il riquadro per prendere il controllo: il cursore resta al suo interno e funziona da trackpad
  (puntatore della TV), con clic, rotella e tasto destro = indietro; *Esc* restituisce il cursore.
- **Testo:** la tastiera del PC scrive nel campo di testo attivo sulla TV.
- **Messaggio a schermo:** mostra un avviso sulla TV.
- **Screenshot:** salva lo schermo della TV in `Download\TV Screenshots`.
- **Invia immagine:** mostra un JPG o PNG del PC sul browser della TV. L'immagine viene ridotta
  a 1920×1080 prima dell'invio; l'originale non viene toccato.
- **Lingua:** italiano e inglese, a scelta dalle Impostazioni (di default segue Windows).
- **Aggiornamenti:** quando esce una nuova versione Windows mostra una notifica e nel pannello
  compare il pulsante **Aggiorna**, che la scarica e la installa.
- **Ricerca della TV** sulla rete e collegamento guidato; avvio automatico con Windows (opzionale).
- **Più TV:** salva più di una TV (per esempio a casa e in ufficio), dai un nome a ciascuna e
  passa dall'una all'altra dal menu che si apre sul titolo del pannello. All'avvio, se è
  raggiungibile una sola delle TV salvate, usa quella; altrimenti resta l'ultima usata.

## Primo avvio

1. Avvia TV Tray: compare l'icona nella barra e il pannello si apre da solo.
2. L'app cerca le TV LG sulla rete. Se ne trova una la collega; sulla TV compare una richiesta
   di accoppiamento: accettala con il telecomando.
3. Da qui in poi il pannello si apre con un clic sull'icona; il tasto destro apre il menu
   (Apri, Spegni TV, Esci).

La TV deve essere accesa e sulla stessa rete del PC. Se la ricerca non la trova, inserisci
l'indirizzo IP a mano con **Inserisci IP**. Per aggiungere un'altra TV in seguito, clicca il
titolo del pannello e scegli **Aggiungi TV**.

Se il collegamento fallisce con «403 Pairing rejected: blacklisted certificate detected»,
aggiorna alla versione 0.4.0 o successiva: i firmware webOS recenti rifiutano la firma che
inviavano le versioni precedenti.

## Dove sono i dati e le chiavi

- La configurazione sta in `%APPDATA%\app.tvtray\config.json`: le TV salvate (nome, indirizzo
  IP, MAC e chiave di accoppiamento di ciascuna) e la lingua. La versione 0.4.0 converte da sola
  il file a TV singola delle versioni precedenti, mantenendo l'accoppiamento; le versioni
  precedenti non leggono il nuovo formato.
- La chiave di accoppiamento è **cifrata con la protezione dati di Windows (DPAPI)**: vale solo
  per il tuo utente su questo PC. Se cambi utente o PC bisogna rifare l'accoppiamento.
- Nessuna chiave è nel codice né nel repository. «Rimuovi questa TV» nelle Impostazioni
  ne cancella nome, indirizzo, MAC e chiave.
- Per l'invio delle immagini l'app apre per breve tempo un piccolo server HTTP sulla rete
  locale, con un indirizzo non indovinabile, e lo chiude dopo un'ora o all'invio successivo.
  Windows può chiedere di consentire l'accesso al firewall.

## Compilare

Servono Rust (toolchain MSVC) e `tauri-cli` 2.x.

```powershell
cd src-tauri
cargo run                 # versione di sviluppo (debug)
cargo tauri build         # installer NSIS in src-tauri\target\release\bundle\nsis
```

L'interfaccia è un unico file `ui/index.html` (HTML, CSS e JavaScript, senza bundler),
incorporato nell'eseguibile al momento della compilazione.

L'installer non ha un certificato di firma per Windows: alla prima esecuzione compare l'avviso
SmartScreen. Gli aggiornamenti sono firmati con la chiave del progetto e l'app rifiuta ogni altro
pacchetto.

Le release si preparano con `pwsh tools/release.ps1`, che richiede quella chiave e crea l'installer
e `latest.json`. Vanno pubblicati insieme nella stessa release: le copie installate leggono
`latest.json` per trovare gli aggiornamenti.

## Struttura

| Percorso | Contenuto |
|---|---|
| `ui/index.html` | Interfaccia del pannello |
| `src-tauri/src/main.rs` | Comandi, tray, finestra, configurazione |
| `src-tauri/src/ssap.rs` | Client SSAP verso la TV |
| `src-tauri/src/discovery.rs` | Ricerca delle TV sulla rete |
| `src-tauri/src/dpapi.rs` | Cifratura della chiave con DPAPI |
| `src-tauri/src/capture.rs` | Screenshot |
| `src-tauri/src/update.rs` | Aggiornamenti dell'app |
| `src-tauri/src/i18n.rs` | Messaggi nativi (italiano e inglese) |
| `tools/release.ps1` | Build di rilascio firmata |
| `tools/screenshots/` | Generatore degli screenshot e della demo in `docs/img` |
| `src-tauri/src/share.rs` | Server temporaneo per l'invio delle immagini |

## Evoluzioni

Le idee rimandate sono in [`ROADMAP.md`](ROADMAP.md) (in inglese).

## Avvertenze e sicurezza

- Il software è fornito «così com'è», senza garanzie di alcun tipo, come indicato nella
  [licenza MIT](LICENSE). Usalo solo con dispositivi tuoi o che sei autorizzato a controllare.
- Non raccoglie dati. L'unico collegamento fuori dalla rete locale è con GitHub, per cercare gli
  aggiornamenti (poco dopo l'avvio e ogni 6 ore) e scaricarli quando lo chiedi.
- Le licenze di terze parti sono elencate in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
- Per segnalare un problema di sicurezza vedi [`SECURITY.md`](SECURITY.md).

## Riconoscimenti

- Il manifesto dei permessi (`src-tauri/src/pairing.json`) deriva da
  [`lgtv2`](https://github.com/hobbyquaker/lgtv2) (licenza MIT).
- Il funzionamento del protocollo SSAP e di Developer Mode è stato ricavato dall'osservazione
  della TV e di [webOS Dev Manager](https://github.com/webosbrew/dev-manager-desktop)
  (Apache-2.0); nessun suo codice è incluso.
- TV Tray non è affiliata a LG Electronics. «LG» e «webOS» sono marchi dei rispettivi proprietari.
