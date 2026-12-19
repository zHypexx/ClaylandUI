# ClaylandUI

Programma per Windows scritto in Rust: un'isola dinamica su un bordo dello schermo e una barra
delle applicazioni che sostituisce quella di Windows, con tema liquid glass.

- Tutte le funzionalità: [FUNZIONALITA.md](FUNZIONALITA.md) (si vede anche in Impostazioni › Funzionalità).
  Ogni funzionalità nuova va aggiunta lì.
- Istruzioni per chi lo usa: [LEGGIMI.txt](LEGGIMI.txt).

## Compilare

1. `python tools\make_res.py` (icone e risorse)
2. `build.cmd` (crea `dist\ClaylandUI.exe` e `ClaylandUI.zip`)

Serve Rust (toolchain GNU). Prove: `cargo test`.

## Pubblicare una versione

1. Alza `version` in `Cargo.toml`, poi `build.cmd`.
2. `powershell -File tools\release.ps1 -Notes "novità"` (serve [GitHub CLI](https://cli.github.com/)
   con `gh auth login`): crea la release `vX.Y.Z` con allegato `ClaylandUI.exe`.

Il programma legge le release di questa repository (Impostazioni › Aggiornamenti): può aggiornarsi
da solo e installare qualsiasi versione dalla 1.7.0 in poi, anche per tornare indietro. Ogni file
scaricato viene controllato con l'impronta SHA-256 che GitHub pubblica per gli allegati.
Perché funzioni le release devono essere pubbliche.

## Licenza

Copyright (C) 2026 zHypexx

ClaylandUI è software libero: puoi ridistribuirlo e modificarlo secondo i termini della
GNU General Public License, versione 3 o (a tua scelta) successiva, pubblicata dalla Free
Software Foundation. È distribuito senza alcuna garanzia. Il testo completo è in [LICENSE](LICENSE).
