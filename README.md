# Postilla

Editor LaTeX per il computer (Windows, Linux e macOS), pensato per i gruppi di ricerca che scrivono articoli a più mani, anche con persone che non conoscono Git.

Il progetto resta un normale repository Git: nessun formato proprietario e nessun server di Postilla. Nell'interfaccia, però, si parla di versioni e cronologia, non di Git.

> **Stato: prototipo.** Si può scrivere, vedere il PDF, tenere le versioni e sincronizzarle con i collaboratori. Il collegamento al repository condiviso va ancora preparato con Git. Finora è stato provato solo su Windows.

## Che cosa fa oggi

- **Scrittura.** Apre una cartella, mostra i file e salva da solo. Se un altro programma ha cambiato il file, si ferma invece di sovrascriverlo.
- **Ricerca.** Cerca e sostituisce nel file aperto (Ctrl+F) e in tutto il progetto (Ctrl+Shift+F). La sostituzione nel progetto si può annullare.
- **File.** Crea, rinomina e aggiunge file e cartelle. Quelli eliminati finiscono nel cestino del computer. Dopo una rinomina, mostra dove il progetto usa ancora il vecchio nome.
- **Suggerimenti.** Mentre si scrive propone comandi, ambienti, riferimenti, file e citazioni, che si trovano anche per autore o titolo.
- **PDF.** Compila sul computer dopo ogni salvataggio e mostra il PDF accanto al testo. Gli errori di LaTeX sono spiegati in parole semplici, con file e riga.
- **Versioni.** Salva una versione con un nome, confronta le versioni parola per parola e torna a una versione precedente. Tornare indietro aggiunge una versione nuova: la storia non viene mai riscritta.
- **Sincronizzazione.** Riceve le modifiche dei collaboratori e invia le proprie, con gli accessi Git già presenti sul computer. Unisce i testi frase per frase.
- **Scelta del testo.** Se due persone hanno cambiato la stessa frase, mostra le due versioni e un'anteprima del risultato. Fino alla conferma i file non cambiano, e si può decidere più tardi.
- **Commenti.** Si seleziona un testo e si preme "Commenta": il commento sta a margine, accanto alle sue parole, con le risposte. Arriva agli altri con la sincronizzazione e non entra nei file LaTeX.
- **Lingue.** Interfaccia in italiano e in inglese.

## Che cosa serve

- **Git** 2.38 o successivo, per le versioni e la sincronizzazione. Con Git 2.28 funzionano solo le versioni.
- **Un programma LaTeX**, per il PDF: TeX Live o [MiKTeX](https://miktex.org/download), oppure [Tectonic](https://tectonic-typesetting.github.io/). Se ce n'è più di uno, Tectonic è la riserva.

Con Tectonic, gli articoli che usano `biblatex` richiedono anche `biber`, da installare a parte.

## Avviare Postilla dal codice

Non ci sono ancora pacchetti da scaricare. Servono:

- Node.js 24, oppure 22 a partire dalla 22.12
- Rust, da [rustup.rs](https://rustup.rs)
- i [prerequisiti di Tauri 2](https://v2.tauri.app/start/prerequisites/) per il proprio sistema

```sh
git clone https://github.com/backsofangels/postilla.git
cd postilla
npm install
npm run tauri dev
```

Il primo avvio compila la parte in Rust e può richiedere qualche minuto.

## Test

```sh
npm test
cd src-tauri
cargo test
```

I test che usano programmi LaTeX veri sono esclusi. Per eseguirli servono TeX Live o MiKTeX, e Tectonic:

```sh
cargo test -- --include-ignored
```

## Com'è fatto

| Parte | Tecnologia |
|---|---|
| App | [Tauri 2](https://v2.tauri.app/), Rust |
| Interfaccia | TypeScript |
| Editor | [CodeMirror 6](https://codemirror.net/) |
| Anteprima | [PDF.js](https://mozilla.github.io/pdf.js/) |
| Versioni | il Git installato sul computer |

- [`PRODUCT.md`](PRODUCT.md): a chi serve e perché
- [`docs/PRIMO-PROTOTIPO.md`](docs/PRIMO-PROTOTIPO.md): le tappe del prototipo
- [`docs/GIT-SENZA-GIT.md`](docs/GIT-SENZA-GIT.md): le parole dell'interfaccia e che cosa fa Git
- [`docs/POSTILLE.md`](docs/POSTILLE.md): il formato dei commenti
- [`design/`](design): i bozzetti

## Prossimi passi

Vengono ora le modifiche degli altri mostrate a margine, le varianti e il collegamento a un progetto condiviso senza usare Git.

## Contribuire

- Si lavora con gitflow: le modifiche partono da `develop`, in un branch `feature/...`.
- I messaggi di commit sono in inglese e seguono [Conventional Commits](https://www.conventionalcommits.org/).

## Licenza

[Apache 2.0](LICENSE).
