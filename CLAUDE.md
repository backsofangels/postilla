# Postilla

Editor LaTeX desktop open source (Linux, Windows, macOS) con collaborazione via Git, per chi non conosce Git.
Utenti principali: gruppi di ricerca. Leggi `PRODUCT.md`, `docs/PRIMO-PROTOTIPO.md` e `docs/GIT-SENZA-GIT.md` prima di scrivere codice.

## Stack
- Tauri 2 (Rust) + interfaccia web in TypeScript
- CodeMirror 6 per l'editor, PDF.js per l'anteprima
- TeX Live o MiKTeX per compilare, Tectonic come riserva, git di sistema per il versionamento (scelte per il prototipo, rivedibili)

## Regole
- La repository dell'utente resta un normale repository Git: nessun formato proprietario.
- Nell'interfaccia non compaiono le parole commit, push, pull, merge, branch.
- Mai perdere testo: niente `reset --hard`, `push --force` o riscrittura della storia.
- Le stringhe dell'interfaccia stanno in file di traduzione (italiano e inglese) fin dall'inizio.
- Lavora una tappa alla volta. A fine tappa l'app deve avviarsi e i test passare.
- La licenza è Apache 2.0: niente dipendenze con licenze incompatibili, per esempio GPL.
