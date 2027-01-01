# Bento · Branding 2027

Trois directions de marque et d'interface, à choisir avant toute modification de l'app.
Rien ici n'est appliqué : aucun fichier de `crates/` n'a été touché.

**À ouvrir : [`index.html`](index.html)** (autonome, 1,7 Mo). En haut de page, un
sélecteur de direction (A, B, C) et de thème (clair, sombre) change tout le reste.
Seule dépendance réseau : Geist (direction B) chargée depuis Google Fonts, avec
repli sur Inter hors ligne.

| Fichier | Rôle |
|---|---|
| `index.html` | La page : références, audit, trois directions maquettées, comparatif |
| `tokens.json` | Les palettes des trois directions, clair et sombre |
| `check.mjs` | Vérifie les contrastes WCAG de `tokens.json` (`node check.mjs`) |
| `logos/` | Icône d'app, version 16 px et logotype de chaque direction, en SVG |
| `audit/` | Captures de l'app actuelle (démo, données fictives) |
| `src/`, `build.mjs` | Sources de la page ; `node build.mjs` régénère `index.html` |

## 1. Ce que disent les références

Les neuf posts X, uistacks.dev et shadcn/ui ont été ouverts dans Chrome ; pour les
vidéos, huit ou neuf instants répartis sur la durée. Le post de Dez Studio est un
carrousel d'images vu seulement en vignette. Huit règles en sortent :

1. **Une bordure veut dire « rempli ».** Une propriété vide est un mot gris, sans cadre.
2. **La profondeur vient des surfaces emboîtées**, pas des filets : panneau, plateau, carte.
3. **La couleur ne sert qu'à l'état.** L'accent de marque est rare.
4. **Le gras est rare.** Une seule chose en gras par zone ; le reste en 400 ou 500.
5. **L'agent a sa ligne** : ce qu'il fait, depuis quand, pour combien, et un bouton pour l'arrêter.
6. **Le mouvement explique puis s'arrête.** Rien ne bouge en permanence, sauf un agent au travail.
7. **Clair et sombre sont dessinés ensemble**, pas l'un déduit de l'autre.
8. **L'expressif va sur le site**, pas dans l'outil.

## 2. Ce qui n'est pas propre aujourd'hui

Relevé sur la démo (`localhost:18090`, en lecture seule) ; détail par écran et
captures dans la page.

| Écran | Constat principal |
|---|---|
| « New issue » | Les sept pastilles sont bordées, y compris les six vides (`compose.rs`, `chip()` trace toujours la bordure ; `set` ne change que la couleur du texte). Libellé « Title » redondant avec le texte d'invite. |
| Liste | Tout est en gras (titre de page, de groupe, d'issue). Date complète répétée sur chaque ligne. Sept cadres à l'écran. |
| Tableau | Trois niveaux de cadres (page, colonne, carte), titres en gras sur deux lignes. |
| Page d'issue | Panneau de propriétés irrégulier : certaines valeurs en pastille, d'autres non. Le travail de l'agent est hors de la page. |
| Réglages | Listes déroulantes à bordure lourde, interrupteur « actif » en rouge. |
| Connexion | Champs en pilule de 44 px alors que tout le reste de l'app a un rayon de 6. |
| Téléphone | En-tête sur trois rangées avant la première issue. |
| Partout | Le rouge a quatre ou cinq sens : sélection, focus, non lu, urgent, erreur, actif. |

Six corrections valent quelle que soit la direction : pastilles vides sans cadre,
un seul gras par zone, dates relatives, rouge réservé à « ce qui t'attend » et à
l'erreur, mêmes rayons à la connexion, propriétés en deux colonnes régulières.

## 3. Les trois directions

### A · Urushi (évolution)

La boîte laquée, calmée : des plateaux emboîtés sans bordure, et la prune ne marque
plus que ce qui t'attend. Garde le logo, les couleurs et les polices actuels.

- **Formes** : Inter + IBM Plex Mono · rayons 4/7/10/13/14 · ligne de 36 · aucune
  bordure entre surfaces, une ombre pour ce qui flotte.
- **Mouvement** : 120 ms, `cubic-bezier(.2,0,0,1)`.
- **Focus et sélection** : à l'encre, plus en rouge.
- **Coût** : 3 à 4 jours. Jetons de `theme.rs`, `chip()`, `tile()`, graisses, dates.

### B · Papier (rupture douce)

Une page blanche, une encre bleue, la profondeur par l'ombre, beaucoup d'air.
Clair d'abord. Nouveau signe (un « b » en deux blocs).

- **Formes** : Geist + Geist Mono (OFL) · rayons 6/9/12/16/20 et pilule · ligne de 40 ·
  trois niveaux d'ombre.
- **Mouvement** : 240 ms, `cubic-bezier(.16,1,.3,1)`, les fenêtres s'ouvrent depuis leur contrôle.
- **Coût** : 6 à 8 jours. Nouvelles polices à embarquer dans le wasm (budget brotli
  presque atteint), ombres à trois niveaux dans le canvas, nouveau logo partout.

### C · Grille (rupture franche)

Un plan technique monochrome : filets d'un pixel, mono pour les données, aucune
couleur d'accent. La seule couleur est l'état des agents.

- **Formes** : IBM Plex Mono pour données, libellés et boutons, Inter pour les titres ·
  rayons 0/2/3 · ligne de 32 · aucune ombre.
- **Mouvement** : 60 ms linéaire, opacité seule ; un curseur clignote au bout de l'étape en cours.
- **Coût** : 5 à 6 jours. Retrait du réglage d'accent (huit couleurs livrées), Plex Mono
  servie aussi sur le web, densité à revoir.

## 4. Jetons

Source : [`tokens.json`](tokens.json) (23 jetons par thème). Extrait :

| Urushi | chrome | base | sub | card | border | title | text | text2 | text3 | accent | primary |
|---|---|---|---|---|---|---|---|---|---|---|---|
| clair | `#f3f1ed` | `#fbfaf8` | `#efede8` | `#ffffff` | `#e0ddd7` | `#1b1a18` | `#2f2d2a` | `#5e5b56` | `#67645f` | `#d5383e` | `#24221f` |
| sombre | `#0d0c0b` | `#151412` | `#1b1a18` | `#211f1d` | `#2c2a27` | `#f7f4ef` | `#e4e1dc` | `#a5a19b` | `#96928c` | `#d5383e` | `#ece9e4` |

| Papier | chrome | base | sub | card | border | title | text | text2 | text3 | accent | primary |
|---|---|---|---|---|---|---|---|---|---|---|---|
| clair | `#f5f6f8` | `#ffffff` | `#f2f3f6` | `#ffffff` | `#e5e7eb` | `#0f1115` | `#1d2129` | `#555d6b` | `#636a78` | `#2854e0` | `#2854e0` |
| sombre | `#0f1012` | `#141518` | `#1b1d21` | `#1b1d21` | `#282b31` | `#ffffff` | `#e6e8ec` | `#a3a9b4` | `#9298a4` | `#3a68ea` | `#3a68ea` |

| Grille | chrome | base | sub | card | border | title | text | text2 | text3 | accent | primary |
|---|---|---|---|---|---|---|---|---|---|---|---|
| clair | `#fafafa` | `#ffffff` | `#f4f4f4` | `#ffffff` | `#e2e2e2` | `#0a0a0a` | `#171717` | `#575757` | `#666666` | `#0a0a0a` | `#0a0a0a` |
| sombre | `#0a0a0a` | `#0a0a0a` | `#141414` | `#0f0f0f` | `#262626` | `#fafafa` | `#e5e5e5` | `#a3a3a3` | `#929292` | `#fafafa` | `#fafafa` |

Couleurs d'état (clair / sombre) :

| | danger | success | warning | info |
|---|---|---|---|---|
| Urushi | `#d5383e` / `#cf3a40` | `#2c7a45` / `#5fb878` | `#8a6000` / `#e0a63a` | `#2c62b8` / `#7fa8e8` |
| Papier | `#d1343d` / `#cf3a44` | `#14794a` / `#4cc38a` | `#8a6100` / `#e5b455` | `#2048c8` / `#94b2ff` |
| Grille | `#c9252d` / `#cf3a40` | `#14753f` / `#46c07a` | `#8a5f00` / `#e8b43c` | `#1d5fd1` / `#6fa8ff` |

### Contrastes

Sortie de `node check.mjs` : tous les textes à 4,5:1 au moins sur toutes les surfaces,
traits de champ et accent à 3:1 au moins.

| Direction | Thème | texte/base | secondaire/base | tertiaire/sub | bouton | champ/base (≥3) | plus faible texte |
|---|---|---|---|---|---|---|---|
| Urushi | clair | 13.2 | 6.5 | 5.0 | 15.2 | 3.7 | 4.51 (success/sub) |
| Urushi | sombre | 14.1 | 7.2 | 5.6 | 15.1 | 3.9 | 4.69 (text3/hover) |
| Papier | clair | 16.1 | 6.6 | 4.9 | 6.1 | 3.4 | 4.55 (text3/hover) |
| Papier | sombre | 14.9 | 7.7 | 5.8 | 4.8 | 4.2 | 4.83 (accentText/accent) |
| Grille | clair | 17.9 | 7.2 | 5.2 | 19.8 | 3.5 | 4.82 (text3/hover) |
| Grille | sombre | 15.7 | 7.8 | 5.9 | 19.0 | 4.3 | 4.85 (blanc/danger) |

## 5. Comparatif et recommandation

| | A · Urushi | B · Papier | C · Grille |
|---|---|---|---|
| Lien avec l'identité actuelle | Fort | Rompu | Rompu |
| Se distingue de Linear et des autres | Oui | Peu | Oui, nettement |
| Thème le plus abouti | Les deux | Clair | Sombre |
| Place des agents | Bonne | Bonne | La meilleure |
| Accueille les non-développeurs | Bien | Le mieux | Moins bien |
| Coût estimé | 3 à 4 jours | 6 à 8 jours | 5 à 6 jours |
| Risque | Paraître « seulement un nettoyage » | Ombres dans le canvas, poids des polices, perte de caractère | Fatigue du mono, retrait des accents |

**Recommandation : A · Urushi, avec deux greffes.** Ce qui gêne aujourd'hui n'est
pas l'identité mais la discipline (graisses, bordures, usage du rouge). A corrige
ces trois points en gardant le seul actif de marque que les concurrents n'ont pas,
pour la moitié du coût des deux autres.

- **Greffe de C** : le journal d'agent en mono avec l'heure à gauche, et les quatre
  couleurs d'état comme seules couleurs fonctionnelles.
- **Greffe de B** : l'ouverture des fenêtres depuis leur contrôle (en 120 ms), et
  les choix à deux ou trois valeurs en segments dans les réglages.

## Contraintes tenues et limites

- La colonne des réglages reste à 960 px dans les trois directions.
- `prefers-reduced-motion` coupe toutes les animations de la page et des maquettes.
- Les estimations de coût sont des ordres de grandeur, pas des mesures.
- Les logotypes sont en texte vif : à vectoriser une fois la direction choisie.
- Maquettes vérifiées dans Chrome à 1440 px et à largeur de téléphone ; ce sont des
  maquettes HTML/CSS, aucun composant ne se réutilise dans l'app (Rust, Rune,
  canvas wasm) : seuls les jetons et les règles se transposent.
