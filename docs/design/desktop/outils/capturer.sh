#!/bin/sh
# Construit les maquettes puis les rend en PNG avec Chromium sans tête.
# Usage : sh outils/capturer.sh   (depuis n'importe où)
set -eu
D=$(cd "$(dirname "$0")/.." && pwd)
M="$D/mockups"
C="$M/captures"
mkdir -p "$C"
python3 -I "$D/outils/construire.py"

rendre() { # rendre <page[#ancre]> <largeur> <hauteur> <png>
  chromium --headless --no-sandbox --hide-scrollbars --window-size="$2,$3" \
    --screenshot="$C/$4" "file://$M/$1" >/dev/null 2>&1
  echo "capture $4"
}

rendre bureau-sombre.html 1440 900 bureau-sombre.png
rendre bureau-clair.html 1440 900 bureau-clair.png
for s in demande-sombre demande-clair selecteur-sombre selecteur-clair parefeu-sombre parefeu-clair; do
  rendre "autorisations.html#$s" 1440 900 "autorisations-$s.png"
done
for s in application-sombre application-clair parefeu-sombre parefeu-clair langue-sombre langue-clair; do
  rendre "parametres.html#$s" 1440 900 "parametres-$s.png"
done
# Pages longues : hauteur lue dans la page (attribut data-hauteur du <body>).
for p in composants schemas; do
  h=$(sed -n 's/.*<body data-hauteur="\([0-9]*\)".*/\1/p' "$M/$p.html")
  rendre "$p.html" 1440 "${h:-4000}" "$p.png"
done
