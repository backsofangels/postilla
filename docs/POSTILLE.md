# Formato dei commenti

I commenti stanno nella cartella `postille/` del progetto, fuori dai file LaTeX. Arrivano ai collaboratori con "Sincronizza", come ogni altro file.

Ogni messaggio è un file JSON in UTF-8. Due persone che scrivono insieme creano due file diversi, quindi non entrano in conflitto. Il nome del file contiene la data e un numero casuale: senza `.json`, è l'identificativo del messaggio.

Il primo messaggio dice di quale testo parla:

```json
{
  "place": {
    "file": "capitoli/metodo.tex",
    "before": "testo subito prima, fino a 60 caratteri",
    "quote": "le parole commentate",
    "after": "testo subito dopo, fino a 60 caratteri"
  },
  "text": "Qui manca la soglia.",
  "author": "Giulia",
  "date": "2026-12-24T10:15:30.000Z"
}
```

Gli altri messaggi indicano il primo, al posto di `place`:

```json
{
  "thread": "2026-12-24T10-15-30-9f86d081884c7d65",
  "text": "Aggiunta.",
  "resolved": true,
  "author": "Marco",
  "date": "2026-12-24T11:02:00.000Z"
}
```

- `resolved` è facoltativo: `true` chiude il commento, `false` lo riapre. Una risposta senza `resolved` lo riapre. Conta l'ultimo messaggio per data.
- Non ci sono numeri di riga, perché cambiano mentre si scrive. Postilla cerca `quote`, e usa `before` e `after` per scegliere tra parole uguali o per ritrovare il punto quando il testo è cambiato.
- Se il testo o il file non ci sono più, il commento resta visibile con le parole di prima.
- Quando un file cambia nome dentro Postilla, cambia anche `place.file`.
- "Torna a questa versione" riporta indietro il testo, non i commenti.
