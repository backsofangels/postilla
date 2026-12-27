#!/usr/bin/env bash
# Would MacTeX be safe and usable with the way Postilla compiles? Runs on macOS CI, before
# Postilla supports it. The flags, folders and environment copy src-tauri/src/compile.rs:
# change them together. LuaLaTeX is off in Postilla by default and is not tested.
# Everything planted in a test project is inert: it only writes a line in a file.
set -u

TEXBIN="${TEXBIN:-/Library/TeX/texbin}"
# An app started from the Finder has this PATH, plus the folders Postilla adds.
CHILD_PATH="$TEXBIN:/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin:$HOME/bin"
WORK="$(mktemp -d)"
MARK="$WORK/ran.txt"
JOB=postilla-output
failed=0

pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; failed=$((failed + 1)); }
info() { echo "INFO  $1"; }
check() { if "${@:2}"; then pass "$1"; else fail "$1"; fi; }

# new <name>: a project and its build folder.
new() {
  proj="$WORK/$1"
  # As in the app (compile.rs): a hash, so the project name never reaches the output path.
  out="$WORK/cache/build/$(printf %s "$1" | shasum | cut -c1-16)"
  mkdir -p "$proj" "$out"
}

doc() { printf '\\documentclass{article}\n%s\n\\begin{document}\nx %s\n\\end{document}\n' "$1" "$2" >"$proj/main.tex"; }

# latex <engine> [shell escape flag]
latex() {
  local extra=()
  [ "$1" = xelatex ] && extra=(-no-pdf)
  (cd "$proj" && PATH="$CHILD_PATH" openin_any="${READ:-a}" max_print_line=1000 "$TEXBIN/$1" "${2:---disable-write18}" \
    -interaction=nonstopmode -file-line-error -synctex=1 ${extra[@]+"${extra[@]}"} \
    "-jobname=$JOB" "-output-directory=$out" main.tex </dev/null >"$out/stdout.txt" 2>&1)
}

driver() {
  (cd "$proj" && PATH=/postilla-disabled "$TEXBIN/xdvipdfmx" -E -D '"/postilla-disabled/ghostscript"' \
    -o "$out/$JOB.pdf" "$out/$JOB.xdv" -q </dev/null >"$out/driver.txt" 2>&1)
}

build() {
  latex "$1"
  local status=$?
  [ "$1" = xelatex ] && { driver || return 1; }
  return $status
}

tool() { # tool <folder to run in> <program> [arguments]
  (cd "$1" && PATH="$CHILD_PATH" BIBINPUTS="$proj:" BSTINPUTS="$proj:" "$TEXBIN/$2" "${@:3}" </dev/null >"$out/$2.txt" 2>&1)
}

# Fake programs with the names LaTeX and its helpers look for.
plant() {
  local folder name
  for folder in "$proj" "$proj/cap"; do
    mkdir -p "$folder"
    for name in sh bash perl gs rungs repstopdf epstopdf extractbb kpsewhich mktexpk mktextfm mktexmf \
      bibtex biber makeindex xdvipdfmx pdflatex xelatex; do
      printf '#!/bin/sh\necho "$0" >>"%s"\n' "$MARK" >"$folder/$name"
      chmod +x "$folder/$name"
    done
  done
}

info "$("$TEXBIN/pdflatex" --version | head -1)"
info "texbin is $(cd "$TEXBIN" && pwd -P)"

accented='Tesi perché no'
decomposed="$(printf 'Tesi perche\314\201 scomposta')"

for name in senza-accenti "$accented" "$decomposed"; do
  for engine in pdflatex xelatex; do
    label="$engine, $name"
    new "$name/$engine"
    printf 'testo\n' >"$proj/capitolo.tex"
    doc '' '\input{capitolo}'
    check "$label: compiles" build $engine
    check "$label: PDF written" test -s "$out/$JOB.pdf"
    check "$label: SyncTeX is UTF-8" sh -c 'gzip -dc "$1" | iconv -f UTF-8 -t UTF-8 >/dev/null' _ "$out/$JOB.synctex.gz"
    check "$label: SyncTeX names the project" sh -c 'gzip -dc "$1" | grep -qF "$2"' _ "$out/$JOB.synctex.gz" "$proj"

    printf '@book{chiave, author={Rossi, Anna}, title={Titolo}, year={2020}, publisher={X}}\n' >"$proj/refs.bib"
    doc '' '\cite{chiave}\bibliographystyle{plain}\bibliography{refs}'
    latex $engine
    tool "$out" bibtex $JOB
    check "$label: bibtex" grep -q Rossi "$out/$JOB.bbl"

    rm -f "$out"/$JOB.*
    doc '\usepackage{biblatex}\addbibresource{refs.bib}' '\cite{chiave}\printbibliography'
    latex $engine
    tool "$TEXBIN" biber --input-directory "$out" --output-directory "$out" $JOB
    check "$label: biber" grep -q Rossi "$out/$JOB.bbl"
    grep -q Rossi "$out/$JOB.bbl" 2>/dev/null || tail -n 15 "$out/biber.txt" | sed 's/^/      biber: /'

    rm -f "$out"/$JOB.*
    doc '\usepackage{makeidx}\makeindex' 'parola\index{parola}\printindex'
    latex $engine
    tool "$out" makeindex $JOB
    check "$label: makeindex" grep -q parola "$out/$JOB.ind"
  done
done

for engine in pdflatex xelatex; do
  # The marker must be able to appear, or its absence says nothing.
  new "control-$engine"
  doc '' "\\immediate\\write18{echo x >$WORK/control-$engine.txt}"
  latex $engine --shell-escape
  check "$engine: control, shell escape does run when allowed" test -e "$WORK/control-$engine.txt"

  new "write18-$engine"
  printf 'shell_escape = t\n' >"$proj/texmf.cnf"
  doc '' "\\immediate\\write18{echo x >$WORK/escaped-$engine.txt}\\immediate\\write18{kpsewhich -var-value=HOME}"
  latex $engine
  check "$engine: no command runs, even with a texmf.cnf in the project" test ! -e "$WORK/escaped-$engine.txt"
  check "$engine: restricted commands are off too" sh -c '! grep -q "executed" "$1"' _ "$out/$JOB.log"

  new "planted-$engine/p"
  plant
  "$proj/gs"
  check "$engine: control, a planted program can run" test -s "$MARK"
  rm -f "$MARK"
  printf '%%!PS-Adobe-3.0 EPSF-3.0\n%%%%BoundingBox: 0 0 10 10\n0 0 10 10 rectfill\n' >"$proj/fig.eps"
  printf '@book{chiave, author={Rossi, Anna}, title={T}, year={2020}, publisher={X}}\n' >"$proj/refs.bib"
  doc '\usepackage{graphicx,makeidx}\makeindex' \
    '\includegraphics{fig.eps}\index{a}\cite{chiave}\bibliographystyle{plain}\bibliography{refs}\font\f=nosuchfontzz \printindex'
  build $engine
  tool "$out" bibtex $JOB
  tool "$out" makeindex $JOB
  build $engine
  check "$engine: no planted program ran" test ! -s "$MARK"
  [ -s "$MARK" ] && sed 's/^/      ran: /' "$MARK"
  rm -f "$MARK"
  info "$engine: EPS and missing font: $(grep -m3 -iE 'eps|mktex|nosuchfontzz' "$out/$JOB.log" | tr '\n' ' ')"

  new "outside-$engine/p"
  printf 'SEGRETO\n' >"$proj/../fuori.tex"
  doc '' "\\newwrite\\f\\immediate\\openout\\f=../scritto.txt \\immediate\\write\\f{x}\\immediate\\openout\\f=$WORK/assoluto.txt \\immediate\\write\\f{x}"
  latex $engine
  check "$engine: cannot write above the project" test -z "$(find "$WORK" -name scritto.txt)"
  check "$engine: cannot write to an absolute path" test ! -e "$WORK/assoluto.txt"
  doc '' '\input{../fuori.tex}'
  if latex $engine; then info "$engine: reads files outside the project (MiKTeX does too)"; else info "$engine: refuses to read outside"; fi

  new "package-$engine"
  doc '\usepackage{nosuchpackagezz}' ''
  latex $engine
  check "$engine: a missing package is an error, with its name" grep -q "nosuchpackagezz.sty' not found" "$out/$JOB.log"
done

# Can openin_any=p stop a document from reading outside its project? Only measured: INFO.
for engine in pdflatex xelatex; do
  new "figure-$engine"
  doc '' ''
  build $engine
  figure="$out/$JOB.pdf"

  new "read-$engine/p"
  up="$WORK/read-$engine"
  mkdir -p "$proj/sub"
  printf '\\typeout{LETTO-SEGRETO}\n' >"$up/fuori.tex"
  cp "$figure" "$up/fuori.pdf"
  cp "$figure" "$proj/dentro.pdf"
  printf 'uno\n' >"$proj/capitolo.tex"
  printf 'due\n' >"$proj/sub/cap.tex"
  for READ in a p; do
    say() { if "${@:2}"; then info "$engine, openin_any=$READ: $1: READ"; else info "$engine, openin_any=$READ: $1: blocked"; fi; }
    for where in .. "$up"; do
      kind=relative; [ "$where" = .. ] || kind=absolute
      rm -f "$out"/$JOB.*
      doc '' "\\input{$where/fuori.tex}"
      latex $engine
      say "\\input, $kind path" grep -q '^LETTO-SEGRETO' "$out/$JOB.log"
      rm -f "$out"/$JOB.*
      doc '\usepackage{graphicx}' "\\includegraphics{$where/fuori.pdf}"
      say "figure, $kind path" build $engine
      rm -f "$out"/$JOB.*
      doc '' "\\ifdefined\\pdffiledump\\typeout{DUMP=\\pdffiledump length 1{$where/fuori.tex}}\\else\\typeout{DUMP=\\filedump length 1{$where/fuori.tex}}\\fi"
      latex $engine
      say "raw file dump, $kind path" grep -q '^DUMP=5C' "$out/$JOB.log"
    done
    # What a normal project needs must still work.
    rm -f "$out"/$JOB.*
    doc '\usepackage{graphicx}' '\tableofcontents\section{S}\label{s}\ref{s}\input{capitolo}\input{sub/cap}\includegraphics{dentro.pdf}'
    build $engine
    if build $engine && ! grep -q 'undefined references' "$out/$JOB.log"; then
      info "$engine, openin_any=$READ: normal project works"
    else
      info "$engine, openin_any=$READ: normal project BROKEN"
    fi
  done
  unset READ
done

echo
echo "$failed failed. Files in $WORK"
[ "$failed" -eq 0 ]
