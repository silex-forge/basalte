#!/usr/bin/env python3
"""Construit les jetons et les maquettes de la charte Silex.

Entrées : outils/sources.toml (couleurs), outils/dimensions.toml (géométrie),
mockups/src/*.html (gabarits), mockups/icons/iconpark/ (IconPark, licence Apache-2.0).
Sorties : tokens.toml, mockups/tokens.css, tableau des contrastes injecté dans
charte.md, mockups/*.html.

Usage : python3 -I outils/construire.py   (depuis n'importe où)
Aucune dépendance hors de la bibliothèque standard de Python 3.11+.
"""
from __future__ import annotations

import math
import re
import sys
import tomllib
import xml.etree.ElementTree as ET
from pathlib import Path

RACINE = Path(__file__).resolve().parent.parent
MAQ = RACINE / "mockups"
THEMES = ("sombre", "clair")

# ---------------------------------------------------------------- couleurs


def oklch_vers_srgb(l: float, c: float, h: float) -> tuple[float, float, float]:
    a = c * math.cos(math.radians(h))
    b = c * math.sin(math.radians(h))
    l_ = l + 0.3963377774 * a + 0.2158037573 * b
    m_ = l - 0.1055613458 * a - 0.0638541728 * b
    s_ = l - 0.0894841775 * a - 1.2914855480 * b
    l3, m3, s3 = l_**3, m_**3, s_**3
    r = 4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3
    g = -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3
    bb = -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3
    return r, g, bb


def _gamma(x: float) -> float:
    x = min(max(x, 0.0), 1.0)
    return 12.92 * x if x <= 0.0031308 else 1.055 * x ** (1 / 2.4) - 0.055


def oklch(l: float, c: float, h: float) -> str:
    """Couleur OKLCH vers hexadécimal sRGB ; réduit le chroma si hors gamut."""
    l = min(max(l, 0.0), 1.0)
    bas, haut = 0.0, c
    if all(-1e-4 <= v <= 1 + 1e-4 for v in oklch_vers_srgb(l, c, h)):
        bas = c
    else:
        for _ in range(30):
            mi = (bas + haut) / 2
            if all(-1e-4 <= v <= 1 + 1e-4 for v in oklch_vers_srgb(l, mi, h)):
                bas = mi
            else:
                haut = mi
    r, g, b = (round(_gamma(v) * 255) for v in oklch_vers_srgb(l, bas, h))
    return f"#{r:02X}{g:02X}{b:02X}"


def luminance(hexa: str) -> float:
    def lin(v: int) -> float:
        s = v / 255
        return s / 12.92 if s <= 0.04045 else ((s + 0.055) / 1.055) ** 2.4

    r, g, b = (int(hexa[i : i + 2], 16) for i in (1, 3, 5))
    return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)


def contraste(a: str, b: str) -> float:
    la, lb = sorted((luminance(a), luminance(b)), reverse=True)
    return (la + 0.05) / (lb + 0.05)


def srgb_lin(hexa: str) -> list[float]:
    def lin(v: int) -> float:
        s = v / 255
        return s / 12.92 if s <= 0.04045 else ((s + 0.055) / 1.055) ** 2.4

    return [lin(int(hexa[i : i + 2], 16)) for i in (1, 3, 5)]


def oklab(rgb_lin: list[float]) -> tuple[float, float, float]:
    r, g, b = rgb_lin
    l = 0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b
    m = 0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b
    s = 0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b
    l, m, s = (math.copysign(abs(v) ** (1 / 3), v) for v in (l, m, s))
    return (0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
            1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
            0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s)


# Simulation des daltonismes complets (Machado, Oliveira, Fernandes 2009,
# sévérité 1), appliquée en sRGB linéaire.
VISIONS = {
    "normale": None,
    "protanopie": [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216],
                   [-0.003882, -0.048116, 1.051998]],
    "deutéranopie": [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413],
                     [-0.011820, 0.042940, 0.968881]],
    "tritanopie": [[1.255528, -0.076749, -0.178779], [-0.078411, 0.930809, 0.147602],
                   [0.004733, 0.691367, 0.303900]],
}


def delta_e(a: str, b: str, vision: str = "normale") -> float:
    """Écart perceptif ΔE OK (×100) entre deux couleurs, vues par `vision`."""
    def vu(x: str) -> list[float]:
        v = srgb_lin(x)
        m = VISIONS[vision]
        if m:
            v = [min(max(sum(m[i][j] * v[j] for j in range(3)), 0.0), 1.0) for i in range(3)]
        return v

    p, q = oklab(vu(a)), oklab(vu(b))
    return 100 * math.dist(p, q)


def ajuster(l0: float, pas: float, fabrique, verifie, borne: float) -> tuple[str, float]:
    """Déplace la clarté par pas de 0,01 jusqu'à ce que `verifie` soit vrai."""
    l = l0
    while True:
        couleur = fabrique(l)
        if verifie(couleur) or (pas > 0 and l >= borne) or (pas < 0 and l <= borne):
            return couleur, round(l, 3)
        l += pas


def deriver(src: dict) -> dict:
    """Applique la règle de dérivation documentée dans la charte (§ 2.3)."""
    nh = src["neutre"]["teinte"]
    ncs = {t: src["neutre"][f"chroma_{t}"] for t in THEMES}
    neutres = {
        t: {k: oklch(v, ncs[t], nh) for k, v in src["neutre"][t].items()} for t in THEMES
    }
    nc = ncs["sombre"]
    for t in THEMES:
        # Jeton réservé au système (cadre des demandes, du sélecteur de fichiers,
        # des bulles d'indicateurs) : jamais exposé à la boîte à outils des applications.
        neutres[t]["cadre_systeme"] = neutres[t]["texte"]
    d = src["danger"]
    dangers = {
        "sombre": {
            "danger": oklch(d["clarte_sombre"], d["chroma_sombre"], d["teinte"]),
            "sur_danger": neutres["sombre"]["bureau"],
        },
        "clair": {
            "danger": oklch(d["clarte_clair"], d["chroma_clair"], d["teinte"]),
            "sur_danger": "#FFFFFF",
        },
    }
    schemas = {}
    for s in src["schema"]:
        h, c = s["teinte_accent"], s["chroma_accent"]
        h1, c1, h2, c2 = s["teinte_1"], s["chroma_1"], s["teinte_2"], s["chroma_2"]
        h3, c3 = s["teinte_3"], s["chroma_3"]
        res = {"nom": s["nom"], "note": s["note"], "teinte_accent": h, "chroma_accent": c,
               "teinte_1": h1, "chroma_1": c1, "teinte_2": h2, "chroma_2": c2,
               "teinte_3": h3, "chroma_3": c3}
        for t in THEMES:
            n = neutres[t]
            fonds = [n["surface"], n["champ"], n["eleve"], n["systeme"]]
            accent = oklch(0.80, c, h)
            sur_accent = oklch(0.20, min(c, 0.04), h)
            if t == "sombre":
                encre, _ = ajuster(
                    0.80, +0.01, lambda l: oklch(l, c, h),
                    lambda x: all(contraste(x, f) >= 4.5 for f in fonds), 0.95)
                selection, _ = ajuster(
                    0.34, -0.01, lambda l: oklch(l, c * 0.35, h),
                    lambda x: contraste(n["texte"], x) >= 4.5 and contraste(encre, x) >= 3,
                    0.26)
                accent_survol = oklch(0.86, c * 0.9, h)
                accent_bord = accent
                # Icônes : encre claire ; corps (1), traits intérieurs (2) et cœur (3) communs aux deux thèmes.
                ic_encre = oklch(0.94, min(c1, 0.02), h1)
                ic_2 = oklch(0.38, c2, h2)
                ic_3 = oklch(0.92, c3, h3)
                ic_1, _ = ajuster(
                    0.74, +0.01, lambda l: oklch(l, c1, h1),
                    lambda x: contraste(x, ic_2) >= 3 and contraste(x, n["surface"]) >= 3, 0.90)
            else:
                encre, _ = ajuster(
                    0.50, -0.01, lambda l: oklch(l, c, h),
                    lambda x: all(contraste(x, f) >= 4.5 for f in fonds + [n["survol"]])
                    and contraste(x, n["bureau"]) >= 3, 0.30)
                selection, _ = ajuster(
                    0.91, +0.01, lambda l: oklch(l, c * 0.35, h),
                    lambda x: contraste(n["texte"], x) >= 4.5 and contraste(encre, x) >= 3,
                    0.97)
                accent_survol = oklch(0.74, c, h)
                accent_bord = encre
                # Icônes : encre sombre ; corps, traits intérieurs et cœur identiques au thème sombre.
                ic_encre = oklch(0.28, min(c1, 0.03), h1)
                ic_2 = oklch(0.38, c2, h2)
                ic_3 = oklch(0.92, c3, h3)
                ic_1, _ = ajuster(
                    0.74, +0.01, lambda l: oklch(l, c1, h1),
                    lambda x: contraste(x, ic_2) >= 3, 0.90)
            res[t] = {
                "accent": accent,
                "accent_survol": accent_survol,
                "sur_accent": sur_accent,
                "accent_bord": accent_bord,
                "encre": encre,
                "focus": encre,
                "selection": selection,
                "icone_encre": ic_encre,
                "icone_1": ic_1,
                "icone_2": ic_2,
                "icone_3": ic_3,
            }
        schemas[s["id"]] = res
    term = {}
    tt = src["terminal"]
    for t in THEMES:
        n = neutres[t]
        p = tt[t]
        couleurs = {"fond": n["champ"], "texte": n["texte"]}
        if t == "sombre":
            couleurs |= {"noir": oklch(0.32, nc, nh), "blanc": oklch(0.80, nc, nh),
                         "noir_vif": oklch(0.62, nc, nh), "blanc_vif": oklch(0.97, nc, nh)}
        else:
            couleurs |= {"noir": oklch(0.25, nc, nh), "blanc": oklch(0.80, nc, nh),
                         "noir_vif": oklch(0.50, nc, nh), "blanc_vif": oklch(0.92, nc, nh)}
        for nom, h in tt["teintes"].items():
            couleurs[nom] = oklch(p["clarte"], p["chroma"], h)
            couleurs[nom + "_vif"] = oklch(p["clarte_vive"], p["chroma"] * 1.1, h)
        term[t] = couleurs
    return {"neutres": neutres, "dangers": dangers, "schemas": schemas, "terminal": term}


# -------------------------------------------------------------- contrastes

PAIRES_NEUTRES = [
    # (premier plan, arrière-plan, seuil, usage)
    ("texte", "bureau", 4.5, "texte sur le bureau"),
    ("texte", "surface", 4.5, "texte courant"),
    ("texte", "champ", 4.5, "saisie, terminal"),
    ("texte", "eleve", 4.5, "menus, infobulles"),
    ("texte", "survol", 4.5, "ligne survolée"),
    ("texte", "systeme", 4.5, "barre de titre, panneau"),
    ("texte_doux", "surface", 4.5, "texte secondaire"),
    ("texte_doux", "champ", 4.5, "texte d'aide dans un champ"),
    ("texte_doux", "systeme", 4.5, "titre de fenêtre inactive"),
    ("texte_doux", "survol", 4.5, "texte secondaire survolé"),
    ("bordure_forte", "surface", 3.0, "contour de contrôle"),
    ("bordure_forte", "champ", 3.0, "contour de champ"),
    ("bordure_forte", "systeme", 3.0, "contour de puce"),
    ("texte_inactif", "surface", 0.0, "texte inactif (exempté WCAG)"),
]


def table_contrastes(c: dict) -> str:
    lignes = []
    lignes.append("#### Base neutre\n")
    lignes.append("| Paire | Usage | Seuil | Sombre | Clair |")
    lignes.append("|---|---|---|---|---|")
    for fg, bg, seuil, usage in PAIRES_NEUTRES:
        vals = []
        for t in THEMES:
            n = c["neutres"][t]
            r = contraste(n[fg], n[bg])
            vals.append(f"{r:.2f}" + ("" if r >= seuil else " ✗"))
        s = "—" if seuil == 0 else f"{seuil:g}:1"
        lignes.append(f"| `{fg}` / `{bg}` | {usage} | {s} | {vals[0]} | {vals[1]} |")
    for t in THEMES:
        pass
    vals = []
    for t in THEMES:
        dg, n = c["dangers"][t], c["neutres"][t]
        vals.append((contraste(dg["danger"], n["surface"]), contraste(dg["danger"], n["champ"]),
                     contraste(dg["sur_danger"], dg["danger"])))
    lignes.append(f"| `danger` / `surface` | texte d'erreur | 4.5:1 | {vals[0][0]:.2f} | {vals[1][0]:.2f} |")
    lignes.append(f"| `danger` / `champ` | erreur sous un champ | 4.5:1 | {vals[0][1]:.2f} | {vals[1][1]:.2f} |")
    lignes.append(f"| `sur_danger` / `danger` | bouton destructif | 4.5:1 | {vals[0][2]:.2f} | {vals[1][2]:.2f} |")
    lignes.append("")
    lignes.append("#### Schémas (sombre / clair)\n")
    lignes.append("| Schéma | `sur_accent`/`accent` (4,5) | `encre`/`surface` (4,5) | `encre`/`systeme` (4,5) | `encre`/`bureau` (3) | `texte`/`selection` (4,5) | `encre`/`selection` (3) |")
    lignes.append("|---|---|---|---|---|---|---|")
    for sid, s in c["schemas"].items():
        cell = []
        for paire in (("sur_accent", "accent"), ("encre", "surface"), ("encre", "systeme"),
                      ("encre", "bureau"), ("texte", "selection"), ("encre", "selection")):
            vs = []
            for t in THEMES:
                n, sc = c["neutres"][t], s[t]
                a = sc.get(paire[0], n.get(paire[0]))
                b = sc.get(paire[1], n.get(paire[1]))
                vs.append(f"{contraste(a, b):.2f}")
            cell.append(" / ".join(vs))
        lignes.append(f"| {s['nom']} | " + " | ".join(cell) + " |")
    lignes.append("")
    lignes.append("#### Icônes trichromes : contrastes (sombre / clair)\n")
    lignes.append("Seuil 3:1 (WCAG 1.4.11, éléments graphiques). « min. fonds » = pire cas "
                  "de `icone_encre` sur `surface`, `champ`, `eleve`, `systeme`, `survol`, `selection`.\n")
    lignes.append("| Schéma | `icone_encre` / min. fonds | `icone_2` / `icone_1` | `icone_3` / `icone_2` | `icone_1` / `surface` (3 en sombre) |")
    lignes.append("|---|---|---|---|---|")
    for sid, s in c["schemas"].items():
        cell = []
        for t in ():
            pass
        vs = {k: [] for k in range(4)}
        for t in THEMES:
            n, sc = c["neutres"][t], s[t]
            fonds = [n["surface"], n["champ"], n["eleve"], n["systeme"], n["survol"], sc["selection"]]
            vs[0].append(f"{min(contraste(sc['icone_encre'], f) for f in fonds):.2f}")
            vs[1].append(f"{contraste(sc['icone_2'], sc['icone_1']):.2f}")
            vs[2].append(f"{contraste(sc['icone_3'], sc['icone_2']):.2f}")
            vs[3].append(f"{contraste(sc['icone_1'], n['surface']):.2f}")
        lignes.append(f"| {s['nom']} | " + " | ".join(" / ".join(vs[k]) for k in range(4)) + " |")
    lignes.append("")
    lignes.append("#### Icônes trichromes : écart visible entre `icone_1` (corps) et `icone_3` (cœur)\n")
    lignes.append("ΔE OK × 100 (distance dans l'espace OKLab), en vision normale et sous "
                  "simulation de daltonisme complet (Machado 2009). Seuil retenu : 10 ; "
                  "ΔL = écart de clarté, que le daltonisme ne change pas.\n")
    lignes.append("| Schéma | Thème | ΔL | normale | protanopie | deutéranopie | tritanopie |")
    lignes.append("|---|---|---|---|---|---|---|")
    for sid, s in c["schemas"].items():
        for t in THEMES:
            a, b = s[t]["icone_1"], s[t]["icone_3"]
            dl = abs(oklab(srgb_lin(a))[0] - oklab(srgb_lin(b))[0]) * 100
            vals = " | ".join(f"{delta_e(a, b, v):.0f}" for v in VISIONS)
            lignes.append(f"| {s['nom']} | {t} | {dl:.0f} | {vals} |")
    lignes.append("")
    lignes.append("#### Terminal (sur `champ`)\n")
    lignes.append("| Couleur | Sombre | Clair |")
    lignes.append("|---|---|---|")
    for nom in c["terminal"]["sombre"]:
        if nom == "fond":
            continue
        vs = [f"{contraste(c['terminal'][t][nom], c['terminal'][t]['fond']):.2f}" for t in THEMES]
        lignes.append(f"| `{nom}` | {vs[0]} | {vs[1]} |")
    return "\n".join(lignes)


def verifier_seuils(c: dict) -> list[str]:
    defauts = []
    for t in THEMES:
        n = c["neutres"][t]
        for fg, bg, seuil, usage in PAIRES_NEUTRES:
            if contraste(n[fg], n[bg]) < seuil:
                defauts.append(f"{t}: {fg}/{bg} {contraste(n[fg], n[bg]):.2f} < {seuil}")
        dg = c["dangers"][t]
        for a, b in ((dg["danger"], n["surface"]), (dg["danger"], n["champ"]), (dg["sur_danger"], dg["danger"])):
            if contraste(a, b) < 4.5:
                defauts.append(f"{t}: danger {a}/{b} {contraste(a, b):.2f}")
        for sid, s in c["schemas"].items():
            sc = s[t]
            tests = [(sc["sur_accent"], sc["accent"], 4.5), (sc["encre"], n["surface"], 4.5),
                     (sc["encre"], n["champ"], 4.5), (sc["encre"], n["eleve"], 4.5),
                     (sc["encre"], n["systeme"], 4.5), (sc["encre"], n["bureau"], 3),
                     (n["texte"], sc["selection"], 4.5), (sc["encre"], sc["selection"], 3),
                     (sc["icone_2"], sc["icone_1"], 3), (sc["icone_3"], sc["icone_2"], 3)]
            if t == "sombre":
                tests.append((sc["icone_1"], n["surface"], 3))
            tests += [(sc["icone_encre"], f, 3) for f in
                      (n["surface"], n["champ"], n["eleve"], n["systeme"], n["survol"], sc["selection"])]
            for a, b, seuil in tests:
                if contraste(a, b) < seuil:
                    defauts.append(f"{t}/{sid}: {a} sur {b} = {contraste(a, b):.2f} < {seuil}")
            for v in VISIONS:
                if delta_e(sc["icone_1"], sc["icone_3"], v) < 10:
                    defauts.append(f"{t}/{sid}: icone_1/icone_3 trop proches en vision {v}")
    return defauts


# ----------------------------------------------------------- tokens.toml


def ecrire_tokens(c: dict, dims_texte: str) -> None:
    o = ["# Jetons de conception de Silex — fichier versé, dérivé de outils/sources.toml",
         "# (couleurs) et outils/dimensions.toml (géométrie). Ne pas éditer à la main :",
         "# modifier ces sources, puis relancer la dérivation (aujourd'hui",
         "# outils/construire.py, outil de documentation ; au premier jalon du bureau,",
         "# l'outil de construction du projet, xtask).",
         "# Couleurs : sRGB, hexadécimal #RRGGBB, toujours opaques.",
         "#",
         "# Chargement par la boîte à outils (interface de thème) :",
         "#   palette(schéma, thème) = [theme.<thème>.neutre] + [theme.<thème>.etat]",
         "#                          + [schema.<schéma>.<thème>]",
         "# Les noms de champ des trois tables sont disjoints : on les fusionne en",
         "# une seule table plate de couleurs, indexée par nom de jeton. Le terminal",
         "# lit en plus [theme.<thème>.terminal]. Les tables sans thème ([espace],",
         "# [trait], [pan], [strate], [hauteur], [icone], [police], [texte],",
         "# [mouvement]) valent pour toutes les combinaisons. `cadre_systeme` est",
         "# réservé au compositeur et au courtier d'autorisations : la boîte à outils",
         "# ne l'expose jamais aux applications.",
         "",
         "[meta]",
         'version = "0.1.0"',
         'schema_par_defaut = "etincelle"',
         'theme_par_defaut = "sombre"',
         f"schemas = [{', '.join(repr(k).replace(chr(39), chr(34)) for k in c['schemas'])}]",
         'themes = ["sombre", "clair"]',
         ""]
    for t in THEMES:
        o.append(f"[theme.{t}.neutre]")
        for k, v in c["neutres"][t].items():
            o.append(f'{k} = "{v}"')
        o.append("")
        o.append(f"[theme.{t}.etat]")
        for k, v in c["dangers"][t].items():
            o.append(f'{k} = "{v}"')
        o.append("")
        o.append(f"[theme.{t}.terminal]")
        for k, v in c["terminal"][t].items():
            o.append(f'{k} = "{v}"')
        o.append("")
    for sid, s in c["schemas"].items():
        o.append(f"[schema.{sid}]")
        o.append(f'nom = "{s["nom"]}"')
        o.append(f'note = "{s["note"]}"')
        o.append("# sources OKLCH (teinte en degrés, chroma)")
        for k in ("teinte_accent", "chroma_accent", "teinte_1", "chroma_1", "teinte_2", "chroma_2",
                  "teinte_3", "chroma_3"):
            o.append(f"{k} = {s[k]}")
        o.append("")
        for t in THEMES:
            o.append(f"[schema.{sid}.{t}]")
            for k, v in s[t].items():
                if not k.startswith("_"):
                    o.append(f'{k} = "{v}"')
            o.append("")
    o.append("# ---------------------------------------------------------------")
    o.append("# Géométrie, typographie, mouvement (copie de outils/dimensions.toml)")
    o.append("# ---------------------------------------------------------------")
    o.append(dims_texte.split("\n", 4)[-1] if dims_texte.startswith("#") else dims_texte)
    (RACINE / "tokens.toml").write_text("\n".join(o), encoding="utf-8")
    tomllib.loads((RACINE / "tokens.toml").read_text(encoding="utf-8"))  # doit relire


# -------------------------------------------------------------- tokens.css


def css_nom(k: str) -> str:
    return k.replace("_", "-")


def ecrire_css(c: dict, dims: dict) -> None:
    o = ["/* FICHIER GÉNÉRÉ par outils/construire.py — ne pas éditer. */"]
    for t in THEMES:
        o.append(f'[data-theme="{t}"] {{')
        for k, v in c["neutres"][t].items():
            o.append(f"  --{css_nom(k)}: {v};")
        for k, v in c["dangers"][t].items():
            o.append(f"  --{css_nom(k)}: {v};")
        for k, v in c["terminal"][t].items():
            o.append(f"  --t-{css_nom(k)}: {v};")
        o.append("}")
        for sid, s in c["schemas"].items():
            o.append(f'[data-theme="{t}"][data-schema="{sid}"] {{')
            for k, v in s[t].items():
                if not k.startswith("_"):
                    o.append(f"  --{css_nom(k)}: {v};")
            o.append("}")
    o.append(":root {")
    for groupe in ("espace", "trait", "pan", "strate", "hauteur"):
        for k, v in dims[groupe].items():
            o.append(f"  --{groupe}-{css_nom(k)}: {v}px;")
    o.append("}")
    (MAQ / "tokens.css").write_text("\n".join(o) + "\n", encoding="utf-8")


# ---------------------------------------------------------------- icônes

ELEMENTS_PERMIS = {"path", "circle", "rect", "line", "polyline", "polygon", "ellipse"}
ATTRS_PERMIS = {"d", "cx", "cy", "r", "rx", "ry", "x", "y", "x1", "y1", "x2", "y2",
                "width", "height", "points", "fill-rule", "clip-rule", "stroke-linecap",
                "stroke-linejoin", "stroke-miterlimit"}
# Les quatre couleurs « gabarit » d'IconPark et l'emplacement qu'elles désignent.
EMPLACEMENTS = {"black": "A", "#000": "A", "#000000": "A",      # trait extérieur
                "#2f88ff": "B",                                  # remplissage extérieur
                "white": "C", "#fff": "C", "#ffffff": "C",       # trait intérieur
                "#43ccf8": "D"}                                  # remplissage intérieur
# Épaisseur du trait IconPark (4 sur 48) ramenée à un nombre entier de pixels.
FACTEUR_TRAIT = {16: 0.75, 24: 1.0, 32: 0.75, 48: 1.0, 64: 0.75}
_cache_icones: dict[tuple[str, int], str] = {}
# Bilan de la règle trichrome, imprimé par main() : nom -> (emplacements d'origine, après).
BILAN_ICONES: dict[str, tuple[str, str]] = {}
MARGE_PLAQUE = 4      # la plaque déborde des traits intérieurs d'un trait (4 unités)
RETRAIT_CORPS = 3     # et reste à 3 unités du bord du corps (demi-trait + 1)
AIRE_MIN_PLAQUE = 36  # une plaque plus petite que 6 × 6 unités ne se verrait pas


def _boite(balise: str, a: dict) -> tuple[float, float, float, float] | None:
    """Boîte englobante (unités de la grille 48) ; chemins en commandes absolues M L H V C Z."""
    if balise == "rect":
        x, y = float(a.get("x", 0)), float(a.get("y", 0))
        return x, y, x + float(a["width"]), y + float(a["height"])
    if balise == "circle":
        cx, cy, r = float(a["cx"]), float(a["cy"]), float(a["r"])
        return cx - r, cy - r, cx + r, cy + r
    if balise != "path":
        return None
    xs, ys, x, y, cmd = [], [], 0.0, 0.0, "M"
    jetons = re.findall(r"[A-Za-z]|-?(?:\d+\.?\d*|\.\d+)(?:e-?\d+)?", a["d"])
    i = 0
    while i < len(jetons):
        t = jetons[i]
        if t.isalpha():
            if t.islower():
                raise SystemExit(f"commande relative non prise en charge : {t}")
            cmd = t
            i += 1
            continue
        if cmd in "ML":
            x, y = float(t), float(jetons[i + 1]); i += 2
        elif cmd == "H":
            x = float(t); i += 1
        elif cmd == "V":
            y = float(t); i += 1
        elif cmd == "C":
            for k in range(0, 6, 2):
                xs.append(float(jetons[i + k])); ys.append(float(jetons[i + k + 1]))
            x, y = float(jetons[i + 4]), float(jetons[i + 5]); i += 6
        else:
            raise SystemExit(f"commande de chemin inattendue : {cmd}")
        xs.append(x); ys.append(y)
    return min(xs), min(ys), max(xs), max(ys)


def _lire_icone(nom: str) -> list[dict]:
    chemin = MAQ / "icons" / "iconpark" / f"{nom}.svg"
    if not chemin.exists():
        raise SystemExit(f"icône absente : {chemin}")
    elements = []
    for el in ET.fromstring(chemin.read_text(encoding="utf-8")).iter():
        balise = el.tag.split("}")[-1]
        if balise not in ELEMENTS_PERMIS:
            continue
        e = {"balise": balise, "attrs": {k: v for k, v in el.attrib.items()
                                         if k in ATTRS_PERMIS or k == "stroke-width"}}
        for prop in ("fill", "stroke"):
            val = el.attrib.get(prop, "").lower()
            if val in ("", "none"):
                e[prop] = None
            elif val in EMPLACEMENTS:
                e[prop] = EMPLACEMENTS[val]
            else:
                raise SystemExit(f"couleur inattendue {val} dans {nom}")
        elements.append(e)
    return elements


def _emplacements(elements: list[dict]) -> str:
    return "".join(sorted({e[p] for e in elements for p in ("fill", "stroke") if e[p]}))


def _retoucher(nom: str, elements: list[dict]) -> list[dict]:
    """Retouches déclarées dans outils/retouches.toml (remplissages, ajouts)."""
    r = RETOUCHES.get(nom)
    if not r:
        return elements
    elements = [dict(e, attrs=dict(e["attrs"])) for e in elements]
    for indice, emplacement in r.get("remplir", {}).items():
        elements[int(indice)]["fill"] = emplacement
    for indice, emplacement in r.get("tracer", {}).items():
        elements[int(indice)]["stroke"] = emplacement
    ajouts = sorted(r.get("ajouter", []), key=lambda a: -a["avant"])
    for a in ajouts:
        attrs = {k: str(v) for k, v in a.items() if k in ATTRS_PERMIS}
        e = {"balise": a["balise"], "attrs": attrs, "fill": a.get("fill"), "stroke": a.get("stroke")}
        if e["stroke"]:
            e["attrs"].update({"stroke-width": "4", "stroke-linecap": "round", "stroke-linejoin": "round"})
        elements.insert(a["avant"], e)
    return elements


def _plaques(nom: str, elements: list[dict]) -> list[dict]:
    """Règle du cœur : sans emplacement D, une plaque pâle (D) sous chaque groupe de traits
    intérieurs (C), bornée à l'intérieur du corps (B) qui le contient."""
    if "D" in _emplacements(elements):
        return elements
    interieurs = [(i, _boite(e["balise"], e["attrs"])) for i, e in enumerate(elements)
                  if "C" in (e["fill"], e["stroke"])]
    corps = [_boite(e["balise"], e["attrs"]) for e in elements if e["fill"] == "B"]
    groupes: list[list] = []
    for i, b in interieurs:
        for g in groupes:
            gb = g[1]
            if b[0] <= gb[2] + 6 and gb[0] <= b[2] + 6 and b[1] <= gb[3] + 6 and gb[1] <= b[3] + 6:
                g[0].append(i)
                g[1] = (min(gb[0], b[0]), min(gb[1], b[1]), max(gb[2], b[2]), max(gb[3], b[3]))
                break
        else:
            groupes.append([[i], b])
    ajouts = []
    for indices, (x0, y0, x1, y1) in groupes:
        cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
        hotes = [c for c in corps if c[0] <= cx <= c[2] and c[1] <= cy <= c[3]]
        if not hotes:
            continue
        h = min(hotes, key=lambda c: (c[2] - c[0]) * (c[3] - c[1]))
        px0 = max(x0 - MARGE_PLAQUE, h[0] + RETRAIT_CORPS)
        py0 = max(y0 - MARGE_PLAQUE, h[1] + RETRAIT_CORPS)
        px1 = min(x1 + MARGE_PLAQUE, h[2] - RETRAIT_CORPS)
        py1 = min(y1 + MARGE_PLAQUE, h[3] - RETRAIT_CORPS)
        if (px1 - px0) * (py1 - py0) < AIRE_MIN_PLAQUE:
            continue
        ajouts.append((min(indices), {"balise": "rect", "fill": "D", "stroke": None, "attrs": {
            "x": f"{px0:g}", "y": f"{py0:g}", "width": f"{px1 - px0:g}", "height": f"{py1 - py0:g}"}}))
    for avant, e in sorted(ajouts, key=lambda a: -a[0]):
        elements.insert(avant, e)
    return elements


def preparer_icone(nom: str) -> list[dict]:
    """Dessin IconPark d'origine, puis retouches déclarées, puis règle du cœur."""
    origine = _lire_icone(nom)
    elements = _plaques(nom, _retoucher(nom, list(origine)))
    BILAN_ICONES[nom] = (_emplacements(origine), _emplacements(elements))
    return elements


def icone(nom: str, taille: int | None, forme: str = "") -> str:
    """SVG IconPark en ligne, assaini ; chaque couleur gabarit devient une classe d'emplacement.

    `forme` : « multi » (trichrome) ou « trait » (contour seul, couleur du texte).
    Par défaut : trait sous 24 px, multi à partir de 24 px.
    """
    taille = taille or 24
    if taille not in FACTEUR_TRAIT:
        raise SystemExit(f"taille d'icône interdite par la charte : {taille} ({nom})")
    mots = forme.split()
    if not ({"multi", "trait"} & set(mots)):
        mots.append("multi" if taille >= 24 else "trait")
    if "multi" in mots and taille < 24:
        raise SystemExit(f"forme trichrome interdite sous 24 px : {nom}")
    elements = preparer_icone(nom)
    if "multi" in mots:
        ICONES_MULTI.add(nom)
    cle = (nom, taille)
    if cle not in _cache_icones:
        morceaux = []
        for e in elements:
            attrs = [f'{k}="{v}"' for k, v in e["attrs"].items() if k != "stroke-width"]
            if "stroke-width" in e["attrs"]:
                ep = float(e["attrs"]["stroke-width"]) * FACTEUR_TRAIT[taille]
                attrs.append(f'stroke-width="{ep:g}"')
            classes = [p + e[q] for q, p in (("fill", "f"), ("stroke", "s")) if e[q]]
            if classes:
                attrs.append(f'class="{" ".join(classes)}"')
            morceaux.append(f"<{e['balise']} {' '.join(attrs)}/>")
        _cache_icones[cle] = "".join(morceaux)
    return (f'<svg class="ic {" ".join(mots)}" viewBox="0 0 48 48" width="{taille}" '
            f'height="{taille}" fill="none" aria-hidden="true" focusable="false">'
            f'{_cache_icones[cle]}</svg>')


ICONES_MULTI: set[str] = set()
RETOUCHES: dict = {}


def controler_icones() -> list[str]:
    """Chaque icône dessinée en multicolore porte B, C et D (+ le contour A)."""
    problemes = []
    for nom in sorted(ICONES_MULTI):
        if BILAN_ICONES[nom][1] != "ABCD":
            problemes.append(f"icône multicolore sans les trois couleurs : {nom} "
                             f"({BILAN_ICONES[nom][1]})")
    avant = sum(1 for n in ICONES_MULTI if BILAN_ICONES[n][0] == "ABCD")
    tous = sorted(p.relative_to(MAQ / "icons" / "iconpark").with_suffix("").as_posix()
                  for p in (MAQ / "icons" / "iconpark").glob("*/*.svg"))
    fichiers_d = sum(1 for n in tous if "D" in _emplacements(_lire_icone(n)))
    apres = sum(1 for n in ICONES_MULTI if BILAN_ICONES[n][1] == "ABCD")
    retouchees = sorted(n for n in ICONES_MULTI if BILAN_ICONES[n][0] != BILAN_ICONES[n][1])
    print(f"icônes : {len(tous)} fichiers, dont {fichiers_d} avec un cœur (D) d'origine ; "
          f"{len(ICONES_MULTI)} dessinées en multicolore : trois couleurs avant retouche "
          f"{avant}/{len(ICONES_MULTI)}, après {apres}/{len(ICONES_MULTI)} "
          f"({len(retouchees)} retouchées)")
    return problemes


# ------------------------------------------------------------- gabarits

MOTIF_ICONE = re.compile(r"\{\{i:([A-Za-z]+/[a-z0-9-]+)(?::(\d+))?(?::([a-z0-9 -]+))?\}\}")
MOTIF_PART = re.compile(r"\{\{(schemas|themes|part):([a-z0-9._-]+)\}\}")


def developper(texte: str, ctx: dict, c: dict, profondeur: int = 0) -> str:
    if profondeur > 6:
        raise SystemExit("gabarits imbriqués trop profondément")

    def part(m: re.Match) -> str:
        genre, fichier = m.group(1), m.group(2)
        brut = (MAQ / "src" / fichier).read_text(encoding="utf-8")
        sorties = []
        if genre == "part":
            return developper(brut, ctx, c, profondeur + 1)
        if genre == "themes":
            for t in THEMES:
                sorties.append(developper(brut, ctx | {"theme": t, "theme_nom": t.capitalize()}, c, profondeur + 1))
        else:  # schémas × thèmes
            for sid, s in c["schemas"].items():
                for t in THEMES:
                    sorties.append(developper(
                        brut, ctx | {"schema": sid, "schema_nom": s["nom"], "theme": t,
                                     "theme_nom": t.capitalize(), "schema_note": s["note"]}
                        | {"c_" + k: v for k, v in s[t].items()},
                        c, profondeur + 1))
        return "\n".join(sorties)

    texte = MOTIF_PART.sub(part, texte)
    for k, v in ctx.items():
        texte = texte.replace("{{" + k + "}}", str(v))
    texte = MOTIF_ICONE.sub(lambda m: icone(m.group(1), int(m.group(2)) if m.group(2) else None,
                                            m.group(3) or ""), texte)
    if "{{" in texte:
        reste = re.findall(r"\{\{[^}]*\}\}", texte)
        raise SystemExit(f"marqueurs non résolus : {sorted(set(reste))[:8]}")
    return texte


PAGES = {
    # sortie : (gabarit, contexte)
    "bureau-sombre.html": ("bureau.html", {"theme": "sombre", "schema": "etincelle", "titre": "sombre"}),
    "bureau-clair.html": ("bureau.html", {"theme": "clair", "schema": "etincelle", "titre": "clair"}),
    "composants.html": ("composants.html", {"schema": "etincelle"}),
    "schemas.html": ("schemas.html", {}),
    "autorisations.html": ("autorisations.html", {"schema": "etincelle"}),
    "parametres.html": ("parametres.html", {"schema": "etincelle"}),
}

# Ce que le compositeur CPU ne sait pas faire (ou que la charte interdit).
INTERDITS = [
    (r"backdrop-filter", "flou d'arrière-plan"),
    (r"filter\s*:", "filtre (flou, ombre portée)"),
    (r"blur\(", "flou"),
    (r"gradient\(", "dégradé"),
    (r"opacity\s*:", "transparence"),
    (r"rgba\(|hsla\(|#[0-9a-fA-F]{8}\b", "couleur translucide"),
    (r"transform\s*:", "transformation"),
    (r"border-radius\s*:\s*(?!0)", "arrondi (les angles sont taillés)"),
    (r"box-shadow\s*:[^;]*\d+px\s+\d+px\s+[1-9]", "ombre floue"),
    (r"transition|animation|@keyframes", "animation dans une maquette statique"),
    (r"https?://", "ressource externe"),
    (r"<script", "JavaScript"),
]


def controler(nom: str, texte: str) -> list[str]:
    sans_ns = texte.replace('xmlns="http://www.w3.org/2000/svg"', "")
    sans_ns = re.sub(r"/\*.*?\*/|<!--.*?-->", "", sans_ns, flags=re.S)
    return [f"{nom}: {raison} ({m.group(0)!r})"
            for motif, raison in INTERDITS for m in [re.search(motif, sans_ns)] if m]


def main() -> int:
    src = tomllib.loads((RACINE / "outils" / "sources.toml").read_text(encoding="utf-8"))
    dims_texte = (RACINE / "outils" / "dimensions.toml").read_text(encoding="utf-8")
    dims = tomllib.loads(dims_texte)
    c = deriver(src)
    retouches = RACINE / "outils" / "retouches.toml"
    if retouches.exists():
        RETOUCHES.update(tomllib.loads(retouches.read_text(encoding="utf-8")).get("icone", {}))
    defauts = verifier_seuils(c)
    ecrire_tokens(c, dims_texte)
    ecrire_css(c, dims)
    table = table_contrastes(c)
    charte = RACINE / "charte.md"
    if charte.exists():
        t = charte.read_text(encoding="utf-8")
        t2 = re.sub(r"(<!-- contrastes:début -->\n).*?(<!-- contrastes:fin -->)",
                    lambda m: m.group(1) + table.rstrip("\n") + "\n" + m.group(2), t, flags=re.S)
        charte.write_text(t2, encoding="utf-8")
    if "--table" in sys.argv:
        print(table)
    if "--couleurs" in sys.argv:
        for sid, s in c["schemas"].items():
            for t in THEMES:
                print(sid, t, {k: v for k, v in s[t].items()})
        for t in THEMES:
            print(t, c["neutres"][t], c["dangers"][t])
    problemes = list(defauts)
    css = (MAQ / "silex.css")
    if css.exists():
        problemes += controler("silex.css", css.read_text(encoding="utf-8"))
    for sortie, (gabarit, ctx) in PAGES.items():
        g = MAQ / "src" / gabarit
        if not g.exists():
            continue
        html = developper(g.read_text(encoding="utf-8"), ctx, c)
        problemes += controler(sortie, html)
        (MAQ / sortie).write_text(html, encoding="utf-8")
        print("écrit", sortie)
    problemes += controler_icones()
    for p in problemes:
        print("DÉFAUT", p)
    return 1 if problemes else 0


if __name__ == "__main__":
    sys.exit(main())
