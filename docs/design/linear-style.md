# Le style Linear, décortiqué pour Bento

Relevé le 2026-12-20 dans le navigateur, sans compte, sur trois sources publiques :

1. **`linear.app/login`**, qui est le vrai client de l'app (même bundle CSS que l'app connectée). C'est la source des tokens de l'app, en dark puis en light (via `prefers-color-scheme`).
2. **La maquette d'app de la landing** (`linear.app`), un vrai rendu de la sidebar, des onglets et des propriétés, affiché à l'échelle 0,733. Toutes les mesures ci-dessous sont **dé-zoomées** (÷ 0,733).
3. **Les feuilles de style marketing** (`:root`, `[data-theme="dark|light"]`), qui sont lisibles et utilisent des noms clairs.

Je ne me suis connecté à aucun compte. Ce qui n'est visible qu'une fois connecté (vraie liste d'issues, Cmd+K, menus contextuels) est reconstitué à partir des tokens et de la maquette. Ces valeurs sont marquées **~** (estimation). Toute valeur sans ~ a été mesurée.

Complété le 2026-12-31 par le relevé des vidéos, du changelog et de la documentation : [§9](#9-complément-du-2026-12-31--vidéos-changelog-et-docs). Ce que Bento en fait, et son identité propre, sont dans [`bento-identity.md`](bento-identity.md).

Les tokens de l'app sont dans [`theme.rs`](../../crates/bento-app/src/theme.rs), qui fait foi : certaines valeurs ont changé depuis le relevé. Celles du relevé sont en tête de [`menu-and-settings.html`](menu-and-settings.html).

---

## 1. Comment Linear structure son CSS

- **Deux systèmes cohabitent :**
  - **Le site marketing** a des tokens nommés : `--color-bg-primary`, `--color-text-tertiary`, `--font-weight-medium`, `--radius-8`, `--layer-dialog`… Le thème se pose avec `[data-theme="dark|light|glass"]` sur un ancêtre.
  - **L'app** compile ses styles en classes atomiques hachées (`.sx-xxxx`). Ses couleurs passent par environ 137 variables hachées (`--sx-1ubxoo9`…), recalculées par un **générateur de thème en LCH**. D'après les articles de Linear sur leur redesign, ce générateur part de trois entrées : *base*, *accent* et *contrast*. C'est pour ça que les thèmes custom restent cohérents.
- J'ai rendu leur sens aux variables hachées en comptant leurs usages (`background-color`, `color`, `border-color`, `box-shadow`). Le résultat est la couche sémantique des tokens de la maquette, reprise dans `theme.rs`.
- **La cascade se fait en trois étages**, qu'on reproduit tel quel :
  1. **primitives** (typo, radius, z-index, motion, couleurs vives) : constantes ;
  2. **thème** (surfaces, bordures, textes, accent, ombres) : redéfini sous `[data-theme="light"]` ;
  3. **alias de composant** (`--row-hover-bg`, `--button-secondary-bg`…) : ils ne pointent que vers l'étage 2.

  Un composant ne lit jamais une valeur hex. Changer de thème revient à changer une douzaine de variables de l'étage 2.
- **Conventions de nommage observées :**
  - les noms vont du général au particulier, `--{catégorie}-{rôle}-{variante}` (`--color-bg-secondary`, `--color-border-translucent-strong`) ;
  - les tailles portent des noms et pas des nombres (`micro`, `mini`, `small`, `regular`, `large`, `title1-3`) ;
  - les radius portent leur valeur en pixels (`--radius-6`) ;
  - les couches z-index portent leur usage (`--layer-popover`).
- **États :**
  - Linear n'a pas de variable `--hover` générique. Chaque surface a sa paire, par exemple `control-secondary` → `control-secondary-hover`.
  - Les hovers sont protégés par `@media (any-hover: hover) and (any-pointer: fine)`, pour qu'ils ne restent pas collés sur tactile.
  - `[data-suppress-hover]` coupe le hover pendant la navigation au clavier.
- **Mettre `data-theme` sur `<html>`.** Les alias de l'étage 3 sont résolus sur `:root`. Un `data-theme` posé plus bas changerait l'étage 2 sans mettre les alias à jour.

## 2. Palette

### App : dark (thème par défaut)

| Rôle | Token Bento | Valeur | Usage |
|---|---|---|---|
| Chrome | `--bg-chrome` | `#09090a` | fond de l'app et de la sidebar |
| Base | `--bg-base` | `#111212` | panneau de contenu, login |
| Shade | `--bg-shade` | `#151617` | en-têtes de groupe, blocs en retrait |
| Sub | `--bg-sub` | `#191a1b` | hover et sélection de ligne |
| Raised | `--bg-raised` | `#1d1e1f` | menus, popovers, tooltips, Cmd+K |
| Raised hover | `--bg-raised-hover` | `#28292b` | item survolé dans un menu |
| Contrôle secondaire | `--control-secondary` | `#1b1b1c` → `#242526` au hover | boutons gris |
| Contrôle tertiaire | `--control-tertiary-hover` | `#232324`, sélectionné `#28292a` | boutons fantômes |
| Bordures | `--border-faint` / `--border` / `--border-solid` / `--border-strong` | `#1a1b1d` / `#232325` / `#2c2d2f` / `#3f4042` | du séparateur de ligne au contour d'input |
| Translucides | `--bg-translucent` / `--border-translucent` | `#ffffff0b` / `#ffffff14` | posés sur n'importe quel fond |
| Texte titre | `--text-title` | `#ffffff` | titres, éléments actifs |
| Texte primaire | `--text-primary` | `#e2e3e5` | contenu |
| Texte secondaire | `--text-secondary` | `#949597` | méta, icônes, sidebar au repos |
| Texte tertiaire | `--text-tertiary` | `#565658` | placeholders, désactivé |
| Accent | `--accent` | `#5e69d1`, hover `#6974e1` | bouton primaire, focus, sélection |
| Lien | `--accent-link` | `#6f7ffe` | liens |
| Accent teinté | `--accent-tint` | `#1b1e37` | ligne sélectionnée, option choisie |
| Voile | `--bg-overlay` | `#00000066` | derrière les modales |

### App : light

`#eeeeef` chrome, `#f8f8f9` base, `#e9e9ea` shade, popovers blancs `#fefeff`, bordures `#dedede` / `#e1e1e1` / `#d2d2d2`, textes `#1b1b1b` / `#2f2f31` / `#5b5c5e` / `#9c9c9e`. L'accent s'éclaircit à `#6d78d5` (hover `#5e69c1`, plus sombre) et les liens passent à `#3f60d9`.

### Ce qu'il faut retenir

- **Les surfaces dark ne sont pas noires mais gris-neutre très légèrement froid.** Il n'y a que 4 à 8 points de luminosité entre chrome et raised. La profondeur vient des bordures à 0,5 px, pas des ombres.
- **Le texte n'est jamais blanc pur, sauf pour les titres.**
- **L'indigo `#5e6ad2` est la seule couleur de l'UI.** Les couleurs vives sont réservées aux statuts, priorités, labels et avatars.

### Le site marketing (pour info, si on fait une landing)

Fond `#08090a`, panneau `#0f1011`, niveaux `#141516` / `#191a1b`, textes `#f7f8f8` / `#d0d6e0` / `#8a8f98` / `#62666d`, accent `#7170ff`. C'est un peu plus froid et contrasté que l'app.

### Couleurs vives, statuts et priorités

Couleurs vives : indigo `#5e6ad2`, bleu `#4ea7fc`, teal `#00b8cc`, vert `#27a644`, jaune `#f0bf00`, orange `#fc7840`, rouge `#eb5757`.

Statuts (couleurs par défaut des workflows Linear, ~) :

| Statut | Couleur | Icône |
|---|---|---|
| Backlog | `#bec2c8` | cercle en pointillés |
| Todo | `#e2e2e2` | cercle vide |
| In Progress | `#f2c94c` | cercle à moitié rempli |
| Done | `#5e6ad2` | cercle plein avec une coche |
| Canceled | `#95a2b3` | cercle avec une croix |
| Triage | orange | — |

**Priorité :** 3 barres remplies selon le niveau, en pastel : Low 1 en jaune `#f5dc82`, Medium 2 en orange `#f7b27a`, High 3 en rouge `#f28b8b` (Linear les laisse en gris). **Urgent** est un carré rouge vif `#f03a3a` arrondi avec un « ! ». En clair, `Theme::ink` les fonce jusqu'à 3:1. « No priority » est affiché en « — » tertiaire.

## 3. Typographie

- **Police :** Inter Variable, avec `font-feature-settings: "cv01", "ss03"`.
  - `cv01` donne un 1 avec empattement ; `ss03` donne des glyphes plus arrondis.
  - Inter 4 a un axe optique : aux grandes tailles, `font-optical-sizing: auto` bascule seul sur le dessin **Inter Display** (plus serré). Il ne faut pas charger une deuxième famille.
  - Le monospace est Berkeley Mono, sous licence ; on se replie sur `ui-monospace`.
- **Graisses de l'app :** 450 normal, 500 medium, 600 semibold, 700 bold. Le corps de texte est en **450**, pas en 400 : c'est ce qui donne l'aspect « dense mais net ».
  - Le marketing utilise 400 / 510 / 590 / 680.
- **Échelle :**

| Nom | Taille | Usage |
|---|---|---|
| micro | 11px | |
| mini | 12px | méta, tooltips, en-têtes de section |
| **small** | **13px** | **taille par défaut de toute l'UI** (lignes, boutons, sidebar, menus) |
| regular | 15px | éditeur, description d'issue, champ Cmd+K |
| large | 18px | titre du login |
| title3 | 20px | |
| title2 | 24px | titre d'issue |
| title1 | 36px | |

- **Interlignage :** 1,5 en UI, 1,6 pour le texte long. Les contrôles centrent leur texte avec `line-height: <hauteur>`.
- **Letter-spacing :**
  - négatif et léger : −0,01em à 12–13px, −0,011em à 15px, −0,012em de 17 à 24px, −0,022em à partir de 32px ;
  - le hero marketing est à 44px / 590 / −0,01em ;
  - jamais de capitales espacées.
- **Rendu :** toujours `-webkit-font-smoothing: antialiased`.

## 4. Formes, ombres, motion

- **Radius :**

| Valeur | Usage |
|---|---|
| 4px | checkbox, chip inline (0,35em) |
| 6px | items de sidebar, boutons, inputs, items de menu |
| 8px | popovers, menus |
| 12px | modales, Cmd+K, panneau de contenu |
| pilule | onglets de vue, boutons de login, boutons marketing, badges, avatars |

- **Bordures de 0,5px** sur retina (`0.5px solid` ou `box-shadow: 0 0 0 .5px`).
  - En dark, on ajoute souvent un liseré intérieur clair (`inset 0 0 0 .5px #ffffff22`) au lieu d'une ombre portée.
- **Ombres** (dark → light dans la maquette) : `thin` (contour), `low` (bouton), `medium` (menu), `high` (modale ou Cmd+K, empilement de 5 couches).
  - En dark, elles servent à décoller ; le relief vient du liseré.
- **Motion :**
  - **le hover s'allume en 0s et s'éteint en 150ms** (`--speed-highlightFadeIn: 0s`, `--speed-highlightFadeOut: .15s`) : c'est la signature « instantanée » de Linear ;
  - les transitions courtes durent 100ms, les normales 250ms, les lentes 350ms ;
  - courbe `ease-out-quad` par défaut ;
  - les boutons de login font `transition: border .15s, background-color .15s, color .15s, opacity .15s` ;
  - les popovers apparaissent en opacité + `scale(.96→1)` sur environ 150ms (~) ;
  - les entrées de page font `opacity .2s ease-out, transform .2s ease-out` (relevé sur le login) ;
  - tout est coupé sous `prefers-reduced-motion: reduce`.
- **Z-index** (relevés) : header 100, overlay 500, popover 600, command menu 650, dialog 700 (voile à 699), toasts 800, tooltip 1100, menu contextuel 1200.

## 5. Layout de l'app

```
┌──────────┬──────────────────────────────────────────────┐
│ sidebar  │ ┌──────────────────────────────────────────┐ │  fond = --bg-chrome
│ 244px    │ │ header de vue (44px ~)                   │ │
│ --bg-    │ ├──────────────────────────────────────────┤ │  panneau = --bg-base,
│ chrome   │ │ liste / contenu                          │ │  radius 12px, bordure .5px
│          │ │                                          │ │  --border, marge 8px ~
│          │ └──────────────────────────────────────────┘ │
└──────────┴──────────────────────────────────────────────┘
```

Depuis le redesign 2024–2025, le contenu est **un panneau inset** : coins de 12px et bordure de 0,5px, posé sur le fond chrome. La sidebar n'a **ni fond propre ni séparateur** ; elle se confond avec le chrome.

### Sidebar

- **Largeur :** `--sidebar-width: 244px` (mesuré), redimensionnable.
- **En-tête :** sélecteur de workspace (avatar carré de 20px, radius 4–6px, nom en 13px/500), puis à droite les boutons recherche et « nouvelle issue » (28px, ronds au hover). Padding `0 12px 0 20px`.
- **Items :**
  - hauteur 28px, padding `0 8px`, gap 6px entre l'icône et le texte, radius 6px ;
  - texte 13px/500 en `--text-secondary`, icône 16px ;
  - hover : fond `--bg-translucent` (blanc 4–5 %) et texte primaire ;
  - actif : fond `--bg-translucent-strong` (blanc 5–8 %) et texte primaire ;
  - pas de barre colorée à gauche ; seul le fond change.
- **Sections** (« Favorites », « Workspace », « Your teams ») :
  - libellé 12px/500 en `--text-secondary` avec un chevron, repliables ;
  - 2px entre les items, environ 16px avant chaque section.
- **Équipes :** icône carrée colorée de 16px avec radius 4px, puis les sous-items indentés (Issues, Projects, Views).
- **Rail** (nouvelle UI) : colonne d'icônes de 48px à gauche, onglets de 32px avec radius 6px et fond actif `#ffffff0d`. Optionnel pour Bento.

### Header de vue

- Hauteur ~44px, padding `0 16px` ~.
- **À gauche :** fil d'Ariane 13px (icône d'équipe + nom en primaire, `›` en tertiaire), étoile de favori, `···`.
- **Dessous ou à côté :** **onglets pilule**.
  - Hauteur 28px, padding `0 10px`, texte 12px/500.
  - Actif : fond `--control-tertiary-selected`, texte titre et liseré `0 0 0 .5px` clair.
  - Inactif : texte secondaire, fond très légèrement relevé avec un liseré plus discret.
- **À droite :** boutons icône de 28px (filtre, affichage, panneau latéral).

### Liste d'issues ~

- **Ligne :** hauteur ~36px, padding horizontal 12–16px, texte 13px.
- **Colonnes, de gauche à droite :**
  1. priorité (16px) ;
  2. ID `BEN-123` en `--text-secondary`, police tabulaire, largeur fixe d'environ 60px ;
  3. statut (icône de 14px) ;
  4. titre en `--text-primary`, qui prend la largeur restante avec ellipsis ;
  5. labels (pastilles), projet, échéance, assigné (avatar de 16–20px) ;
  6. date de création en `--text-secondary`, alignée à droite.
- **Hover :** fond `--bg-sub`, posé **en retrait de 8px de chaque côté** (`--row-background-inset-start/end: 8px`, mesuré) et avec radius 6px. La ligne surlignée flotte au lieu de toucher les bords.
- **Sélection** (x / clic) : fond `--accent-tint`.
- **Focus clavier** (j/k) : même fond que le hover.
- **Séparateurs :** aucun entre les lignes.
- **En-tête de groupe** (par statut) :
  - hauteur ~36px, fond `--bg-shade`, collant en haut ;
  - contenu : icône de statut, nom en 13px/500, compteur en tertiaire, puis un `+` à droite.

### Panneau latéral et détail d'issue

- Panneau de propriétés à droite, ~320px ~, séparé par une bordure de 0,5px.
- Propriétés en lignes de 32px : libellé en secondaire, valeur sous forme de bouton fantôme (`bur6nq_property` : pilule, padding `3px 6px 3px 8px`, icône + texte 13px, fond `--control-tertiary-hover` au hover).
- Titre d'issue 24px/600, description en 15px/1,6 (éditeur).

### Boutons

| Variante | Fond | Texte | Bord / ombre |
|---|---|---|---|
| Primaire | `--accent` → `--accent-hover` | `#fefeff` | `0 .5px 1px 1px #0000004c` (dark) |
| Secondaire | `--control-secondary` → `…-hover` | `--text-primary` | liseré `--shadow-button-overlay` |
| Fantôme | transparent → `--control-tertiary-hover` | `--text-secondary` → primaire | — |
| Danger | `--danger` → `--danger-hover` | blanc | — |

- **Tailles :** 24 / **28 (défaut)** / 32px, padding horizontal 8 / 12 / 14px, texte 12–13px/500, radius 6px.
- **Bouton icône :** carré 28px.
- **Grands boutons du login :** pilule de 44px, voir § 6.
- **Raccourci clavier dans un bouton :** `<kbd>` de 11px en tertiaire, fond `--bg-translucent`, radius 4px.

### Inputs

- Hauteur 32px ~, padding `0 12px`, radius 6px, fond `--bg-base`, bordure `.5px --border-solid` (`--border-solid-hover` au hover), texte 13px, placeholder tertiaire.
- **Focus :** bordure accent, pas de halo épais (anneau de 1px).
- **Recherche / Cmd+K :** pas de bordure du tout, texte 15px.

### Badges et labels

- Pilule de 20–22px, padding `0 8px`, bordure `.5px --border-solid`, fond transparent, texte 12px/500 en primaire.
- **Pastille de couleur** de 8px ronde avant le texte, qui porte toute la couleur du label.
- Les chips inline dans l'éditeur ont un radius de 0,35em.

### Avatars

- Cercles de 16 / 20 / 24 / 32px.
- Sans photo : initiales en 10–12px/600 sur une couleur dérivée du nom.
- Groupés : chevauchement de −4px avec un anneau `0 0 0 1.5px <fond>` (mesuré dans la maquette : anneau de la couleur du fond).

### Menus contextuels et popovers

Corrigé le 2026-12-20 d'après une capture officielle (voir § 7) :

- Fond `--bg-raised`, bordure `.5px --border-solid`, radius 8px, ombre `--shadow-high`, padding 4px.
- **Items :** hauteur 32px (mesuré), padding `0 8px` dans un surlignage en retrait de 4px, radius 6px, icône 16px en secondaire, texte 13px/450 en primaire.
- **Item survolé ou au clavier :** fond `--bg-raised-hover`, texte et icône passent en `--text-title`.
- **Raccourci à droite :** en **secondaire** (et non en tertiaire comme écrit avant), 12–13px. Les touches sont en primaire et le mot « then » en secondaire (« G then S »).
- **Séparateur :** 0,5px `--border-solid`, **sur toute la largeur du menu** (pas en retrait), marge verticale de 4px.
- **Sous-menu :** triangle plein ▸ à droite, collé au bord du menu parent (1px d'écart), aligné sur l'item qui l'ouvre.
- **Largeur :** environ 224px pour le menu workspace (mesuré) ; min 175px, max 320px ~ ailleurs.
- **Animation** (relevée sur le composant menu du site, qui reprend celui de l'app) : à l'ouverture, opacité 0→1 et translation de 4px vers sa position finale, **80ms** `ease-out-quad` ; fermeture en **60ms**. Il n'y a pas de `scale`, contrairement à ce que j'avais estimé.

### Command menu (Cmd+K)

Corrigé d'après le composant de recherche du site (`wOrUyW_dialog`, même gabarit que dans l'app) :

- Modale centrée horizontalement, **à 13 % du haut** (`13vh`, mesuré), **largeur max 720px** (et non 640px), hauteur max `min(73vh, 500px)`.
- Fond `--bg-raised`, bordure `.5px --border-translucent`, radius 12px, ombre `--shadow-high`, voile `--bg-overlay`.
- Animation : `scaleIn` en 175ms `ease-out-quad` ; le voile apparaît en fondu sur la même durée.
- **En haut :** chip de contexte (« BEN-12 · Titre… ») en 12px tertiaire, puis le champ de 15px sans bordure, **haut de 46px** (et non 56px), padding `0 18px`, curseur de la couleur d'accent, puis une bordure basse de 0,5px.
- **Résultats :** liste avec padding 6px ; titres de groupe de 30px en 11px/500 tertiaire ; **items de 46px** (et non 40px) avec padding `8px 12px`, gap 12px, icône 16px tertiaire, libellé 12–13px secondaire.
- **Item actif :** texte primaire, fond `--bg-sub` en retrait de 2px vertical, radius 8px.
- **Raccourcis :** touches de 20×20px, 11px/500, bordure de 0,5px, radius 3px.

### Modales

- Même habillage que Cmd+K : radius 12px, `--bg-raised`, `--shadow-high`, voile 40 % noir (dark) ou 25 % (light), layer 700.
- La modale « nouvelle issue » fait environ 720px de large ~ : titre en 18px, description en 15px, propriétés en pilules dans la barre du bas, bouton « Create issue » primaire à droite.

### Tooltips

- Fond `--bg-raised`, bordure `.5px --border-solid`, radius 6px, padding `4px 8px`, texte 12px en primaire, raccourci en `<kbd>` tertiaire.
- Délai ~500ms à l'ouverture, puis instantané pour les tooltips voisins (~), layer 1100.

### Focus

- **App :** `outline: 1px solid var(--accent)` (`--focus-ring-width: 1px`, mesuré), offset 2px sur les boutons et `-1px` (intérieur) sur les champs. Uniquement sur `:focus-visible`.
- **Marketing :** 2px avec offset 2px.

### Scrollbars

- Gouttière de 12px.
- Pouce de 6px → 10px quand il est actif, couleur `--scrollbar-color` (blanc 10 % → 20 % au hover → 40 % actif), arrondi, avec 4px d'écart au bord.
- Invisible tant qu'on ne survole pas la zone. On le reproduit avec `scrollbar-width: thin; scrollbar-color: var(--scrollbar-color) transparent`, plus `::-webkit-scrollbar` pour Safari.

## 6. Page de login : structure et styles exacts (mesurés)

Mesures faites dans un viewport de 1024×768.

```
<div class="login">                   plein écran, fond --bg-base (#111212 dark / #f8f8f9 light)
  <div class="login-box">             largeur 288px, centré ; bloc à 192px du haut (≈ 25 %)
    <svg logo>                        48×48, couleur --text-primary (#e2e3e5)
    <h1>Log in to Linear</h1>         margin-top 32px ; 18px / 500 ; --text-primary ; centré
    <div class="login-actions">       margin-top 24px ; flex colonne ; gap 16px
      <button primaire>               « Continue with Google »
      <button secondaire> ×3          « Continue with email », « …SAML SSO », « Log in with passkey »
    </div>
    <p class="login-foot">            margin-top 32px ; 13px / 450 ; --text-secondary (#949597)
      Don't have an account? <a>Sign up</a> or <a>learn more</a>
    </p>                              liens : --text-primary, 13px / 450, transition color .15s
  </div>
</div>
```

**Boutons du login :**

- Largeur 288px (100 %), **hauteur 44px**, padding `0 18px`, **radius 9999px**, texte 13px/500, centré.
- Bordure `.5px solid transparent`.
- Transition : `border .15s, background-color .15s, color .15s, opacity .15s`.
- **Primaire :** fond `#5e69d1`, texte `#fefeff`, ombre `0 .5px 1px 1px #0000004c`, hover `#6974e1`.
  - En light : fond `#6d78d5`, ombre `0 3px 6px -2px #00000005, 0 1px 1px #0000000a`.
- **Secondaire :** fond `#1b1b1c`, texte `#e2e3e5`, pas d'ombre, hover `#242526`.
  - En light : fond `#fefeff`, texte `#2f2f31`, hover `#f3f3f3`.
- **« Continue with email »** remplace le bloc par un input email (même largeur, 44px, pilule) puis un bouton primaire.

Le conteneur a `padding: 48px 0 88px` (le bloc est donc un peu au-dessus du centre). Il entre en `opacity` + `transform`, `.2s ease-out`. Pas de carte, pas de fond décoratif, pas d'illustration : un logo, un titre, des boutons.

Pour Bento, il suffit de remplacer « Google / SAML / passkey » par « Continue with email » en primaire (ou par les fournisseurs qu'on supporte vraiment) et de garder exactement ce gabarit.

## 7. Menu workspace et Settings (sources : démos)

Maquette de référence : [`menu-and-settings.html`](menu-and-settings.html).

### Sources

| # | Source | Ce qu'elle montre |
|---|---|---|
| S1 | [Doc « Workspaces »](https://linear.app/docs/workspaces), capture [switcher](https://webassets.linear.app/images/ornj730p/production/978e5db54e597de0441d6a8cf8e6dd650a237aed-1264x673.png) (@2x) | menu workspace ouvert avec le sous-menu « Switch workspace » |
| S2 | [Doc « Preferences »](https://linear.app/docs/account-preferences), capture [preferences](https://webassets.linear.app/images/ornj730p/production/4f79d61790a704d7e47e00611e8615a30f932979-2084x1633.png) (@2x) | page de settings : groupes en carte, lignes, selects, toggles |
| S3 | [Changelog du 18/12/2024 « Personalized sidebar and new settings pages »](https://linear.app/changelog/2024-12-18-personalized-sidebar), capture [team settings](https://webassets.linear.app/images/ornj730p/production/b6f9c5397967c57a1833eb0e78f9ca056dd2fa55-3312x1732.png) | sidebar des settings, en-tête « Icon & Name », lignes avec icône et chevron |
| S4 | CSS du site (`linear.app`) : composants menu `_0AH76q_*` et recherche `wOrUyW_*` | durées d'animation, hauteurs d'items, séparateurs |
| S5 | CSS de l'app (`linear.app/login`) : variables `--settings-list-view-*` | radius, paddings et hauteurs des lignes de settings |

Les mesures des captures ont été faites au pixel, sur l'image décodée dans un canvas, puis ramenées en px CSS (÷2 pour S1 et S2, ÷1,85 environ pour S3). Les couleurs des captures datent d'un thème un peu plus bleuté que le thème actuel. **Dans la maquette, on garde donc les tokens du relevé** (relevés sur l'app actuelle) et on ne reprend des captures que la géométrie.

### Menu workspace (S1, S4)

**Déclencheur :**

- bouton en haut à gauche de la sidebar : avatar carré du workspace de 20px (radius 4px, initiales 10px/600 sur une couleur), nom en 13px/600 en `--text-title`, chevron ▾ de 12px en secondaire ;
- hauteur 28px, padding `0 6px`, radius 6px, fond `--bg-translucent` au hover et quand le menu est ouvert ;
- à droite dans la même rangée : bouton recherche (icône seule) et bouton « nouvelle issue », un carré de 28px avec fond `--control-secondary`, radius 8px.

**Panneau :**

- s'ouvre **4px sous le bouton**, aligné à gauche ;
- **largeur ≈ 224px**, padding 4px 0, radius 8px, bordure `.5px`, fond `--bg-raised`, ombre `--shadow-high` ;
- pas de titre ni d'en-tête : le premier item commence directement.

**Contenu, dans l'ordre exact de S1 :**

```
Preferences                       G then S
─────────────────────────────────────────────  séparateur pleine largeur
Workspace settings
Invite and manage members
─────────────────────────────────────────────
Switch workspace           O then W      ▸
Log out                              ⌥ ⇧ Q
```

- Items de 32px, texte 13px/450 en primaire, padding `0 12px` (surlignage en retrait de 4px, radius 6px) ;
- **pas d'icônes** dans ce menu ;
- raccourcis alignés à droite : touches en primaire, « then » en secondaire, symboles ⌥ ⇧ en secondaire ;
- item survolé : fond `--bg-raised-hover`.

**Sous-menu « Switch workspace » :**

- s'ouvre au survol, collé à droite du menu (1px d'écart) ; son premier item est aligné sur « Switch workspace » ;
- largeur ≈ 228px, même habillage que le menu parent ;
- en-tête non cliquable : l'**email du compte** en 13px secondaire, hauteur 32px ;
- une ligne par workspace : avatar carré de 18px (radius 4px, initiales blanches 9px/600 sur couleur), nom en 13px primaire, **coche ✓ en secondaire à droite** pour le workspace courant ;
- dans Linear viennent ensuite un séparateur et « Create or join a workspace… » (S1, texte de la doc).

**Raccourci global :** `O` puis `W` ouvre directement le choix du workspace (S1).

### Pages Settings (S2, S3, S5)

**Shell :**

- L'app est remplacée par un **shell de settings** : même fond chrome, sidebar à gauche, contenu dans le même panneau inset.
- La sidebar des settings fait la même largeur que celle de l'app (~220–244px) :
  - en haut, **« ‹ Back to app »** en 13px secondaire ;
  - puis des sections titrées en 12px/500 secondaire (**Account**, **Features**, **Administration** (admins seulement), **Your teams**) ;
  - items de 28px avec icône 16px, identiques à ceux de l'app.

**Contenu :**

- Colonne centrée, **largeur max 640px** (mesuré sur S2), marge haute ~64px.
  - **Choix de Bento : 960px**, et non 640px, pour réduire les marges sur un petit écran (décision de l'utilisateur). C'est voulu : ne pas le signaler comme un écart.
- Fil d'Ariane optionnel en haut à gauche (« ‹ Teams », 13px secondaire).
- Titre de page en 24px/500 `--text-title` (S2 : « Preferences »), puis ~32px d'espace.
- Titre de groupe en 15px/500 primaire, 12px au-dessus de sa carte, et ~48px entre deux groupes.

**Carte de groupe** (S2, S5) :

- fond `--bg-shade-hover` (`#171719`, mesuré `#17181a` sur S2 et S3), bordure `.5px --border-solid`, **radius 10px** (`--settings-list-view-item-radius: 10px`) ;
- les cartes d'un même groupe sont espacées de 12px (`--settings-list-view-box-spacing`).

**Ligne de réglage :**

- **hauteur min 60px** (`--settings-list-view-item-min-height: 60px`, confirmé sur S2), padding `12px 16px`, gap 12px ;
- à gauche, le libellé en 13px/500 primaire et la description en 13px/450 secondaire dessous ;
- à droite, le contrôle ;
- séparateurs de 0,5px `--border` **en retrait de 16px** (ils ne touchent pas les bords de la carte).

**Ligne de navigation** (S3) :

- tuile d'icône de 28px (radius 6px, fond `--control-secondary`, icône 16px secondaire) ;
- titre et description ;
- à droite, un résumé en 12px secondaire (« 3 members », « Off ») et un chevron ›.

**Contrôles :**

- select de 32px, radius 8px, fond `--control-secondary`, bordure `.5px --border-solid`, texte 13px et chevron ▾ ;
- toggle de 30×18px ~, fond `--accent` quand il est activé, pastille blanche ;
- input texte de 28–32px dans les cartes, fond `--bg-base` (plus sombre que la carte).

**En-tête « Icon & Name »** (S3, page d'équipe), même gabarit pour le workspace :

- une carte sur une rangée : libellé « Icon & Name » en 12px/500 primaire, puis la tuile d'icône de 28px suivie de l'input du nom ;
- à côté, « Identifier » avec une note secondaire « · Used in issue IDs » et son input court.

**Page Workspace** (S1 doc, texte) :

- logo, nom et URL (`linear.app/<slug>`) modifiables par les admins ;
- « Time & region » ;
- en bas, la suppression : seuls les owners (et parfois les admins) peuvent la lancer, un code de confirmation est envoyé par email et la suppression a lieu 48h plus tard, annulable pendant ce délai ;
- Linear ne montre pas de « danger zone » rouge criarde : c'est une carte comme les autres, avec un bouton **danger** à droite.

**Liste des workspaces :**

- Linear n'a pas de page dédiée : on change de workspace depuis le menu.
- Pour Bento, la maquette propose une page « Workspaces » sur le même gabarit : une carte avec une ligne par workspace (avatar 28px, nom, URL en secondaire, rôle à droite, chevron) et un bouton primaire « Create workspace » à droite du titre de page. C'est une **extrapolation** dans le style Linear, pas une copie d'écran.

### Corrections apportées au reste de la spec

- **Menus :** séparateurs en pleine largeur et en 0,5px, raccourcis en secondaire (et non tertiaire), animation de 80ms par translation de 4px (et non `scale`).
- **Cmd+K :** largeur 720px (et non 640px), champ de 46px (et non 56px), items de 46px (et non 40px).

## 8. Ce que Bento fait, là où le relevé laisse le choix

Le nom, le logo et les icônes sont ceux de Bento. Rien ne vient des images ou des textes de Linear.

- **Couleurs d'identité :** une équipe, ou une personne sans photo, prend l'une des 8 couleurs de `IDENTITIES`, toujours la même, tirée de la clé de l'équipe ou du nom de la personne (`theme::identity`). L'espace de travail garde la couleur que son admin a choisie.
- **Lettres sur une couleur :** blanches, ou presque noires sur une couleur claire (`theme::letters_on`), pour garder 4,5:1.
- **Marque d'équipe :** un carré à la couleur de l'équipe, avec la première lettre de sa clé (`ui::team_mark`).
- **Couleurs choisies (états, projets) :** `Theme::ink` rapproche une couleur du texte jusqu'à 3:1 avec la page. Un jaune pâle reste donc visible en clair.
- **Icônes d'état :** ce qui reste à faire est un contour. Ce qui est terminé, annulé ou urgent est plein, avec son signe découpé.
- **Cartes** (réglages, chiffres, commentaires) : fond `Theme::card`, un peu plus clair que la page en dark et blanc en light, avec une bordure de 0,5px.
- **Onglets pilule :** un seul composant, `ui::tab`. L'actif a un liseré de 0,5px (`field_border`).
- **En-tête d'une équipe :** le titre, les vues, puis les boutons icône à droite. Sur téléphone, les onglets d'une équipe, d'une vue ou d'un projet passent sur une deuxième ligne.
- **Listes de projets, d'initiatives et de documents :** une ligne de 32px nomme les colonnes (`projects::columns`), en 12px tertiaire. Un téléphone garde la dernière colonne.
- **Panneau de contenu :** la marge de 8px est un padding autour du panneau. Une marge sur le panneau ferait déborder les pages aussi hautes que lui.
- **Ce qui n'existe pas encore** (« Vues » dans la sidebar, l'onglet « Suivis ») : à 50 % d'opacité, comme un bouton désactivé.
- **Réglages :** la colonne de contenu fait 960px au plus, et non 640px. C'est un choix pour Bento.
- **Cmd+K :** sans titres de groupe ni chip de contexte.
- **Couleurs :** depuis le 2026-12-31 la palette n'est plus celle du relevé (§2). Les gris sont chauds, l'accent est choisi par chacun et le bouton principal est à l'encre : voir [`bento-identity.md`](bento-identity.md). La géométrie du relevé (§3 à §5) reste la référence.
- **Chargement de la page web :** le symbole de Bento centré sur le fond de la page, en clair ou en dark selon le système, et `theme-color` à la couleur du chrome (`web/index.html`).

## 9. Complément du 2026-12-31 : vidéos, changelog et docs

Relevé dans le navigateur, toujours sans compte. Chaque constat donne sa source, et pour une vidéo l'instant regardé. Ce qui n'a pas pu être lu est dit en fin de section : rien n'en est déduit.

### Sources

| Id | Source | Ce qui a été regardé |
|---|---|---|
| V1 | Vidéo du billet « A calmer interface for a product in motion » (`linear.app/now/behind-the-latest-design-refresh`, 12 mars 2026), fichier `a8da43a8…c997.mp4`, 9,04 s, 3456×2234 | Images à 1,5 s, 4,5 s et 7,5 s : la page d'une initiative dans l'app de bureau |
| V2 | Trois vidéos de la page `linear.app/changelog` : `9e1278d8…mp4` (29,7 s), `80f59b06…mp4` (28,5 s), `3922f252…mp4` (17,2 s) | Deux instants chacune (7,4 s et 20,8 s ; 8,5 s et 21,3 s ; 5,2 s et 12,9 s) |
| B1 | Images du même billet : le schéma des en-têtes, la sidebar avant/après, les bordures avant/après, l'image d'ouverture | Toutes, à leur taille d'origine |
| C1 | Changelog du 2026-03-12, « UI refresh » | Texte |
| C2 | Changelog du 2026-09-03, « Priority inbox » | Image de l'Inbox |
| D1 | `linear.app/docs/display-options` | Texte et capture du popover Display |
| D2 | `linear.app/docs/board-layout` | Texte et illustration |
| D3 | `linear.app/docs/filters` | Texte et capture de la barre de filtres |
| D4 | `linear.app/docs/my-issues` | Capture |
| D5 | `linear.app/docs/account-preferences`, `/docs/custom-views`, `/docs/favorites`, `/docs/timeline` | Texte |

**Les vidéos se lisent toutes.** V1 montre la vraie app. Les trois de V2 sont du montage publicitaire (texte plein écran, cartes floutées et inclinées, logos) : on n'y voit presque pas d'interface, et rien n'en est tiré ici. Dans V1 la barre d'outils de développement porte un interrupteur « UI Facelift 2026 », mais les trois images sont identiques : la bascule elle-même n'a pas été vue.

### La refonte de mars 2026 (C1, B1, V1)

- **Intention :** une interface « plus calme ». Les en-têtes, la navigation et les contrôles de vue sont les mêmes partout ; les icônes sont redessinées plus petites ; la sidebar est plus sombre et plus discrète que le contenu (C1).
- **Couleur :** le gris quitte le bleu froid pour un gris plus chaud et moins saturé. Les bordures sont plus douces, les coins arrondis, et il y a moins de séparateurs (C1, B1 « bordures avant/après »).
- **Thèmes :** générés en LCH à partir de trois entrées, la base, l'accent et le contraste (C1). C'est ce que le réglage « contraste » expose à l'utilisateur.
- **En-têtes en quatre couches** (B1, schéma) : 01 App, 02 barre de lieu (fil d'Ariane, étoile, cloche, `⋯`), 03 barre de vue (onglets, filtres, affichage), 04 contenu. Les boutons d'icône sont ronds, de 28 à 32px.
- **Sidebar** (B1 avant/après, V1 à 1,5 s) : icônes plus fines, texte atténué pour ce qui n'est pas actif, plus d'air vertical, bouton de création rond, titres de section avec un petit triangle qui les replie (« Workspace ▾ », « Favorites ▸ », « Your teams ▸ »).
- **Onglets** (B1, V1 à 4,5 s) : des pilules, pleines pour l'onglet actif, à la place de l'ancien contrôle segmenté rectangulaire. Les boutons texte « Filter » et « Display » deviennent des boutons d'icône.
- **Page de détail** (V1, les trois instants) : colonne de contenu centrée (icône, titre d'environ 24px, sous-titre, lignes de propriétés), panneau droit d'environ 250px ~ fait de sections repliables (« Properties ▾ », « Progress ▾ »), contrôle segmenté dans le panneau, bouton d'aide `?` en bas à gauche.

### Liste, filtres et tableau (D1 à D4)

- **Barre de filtres** (D3, capture) : chaque filtre actif est une puce en trois parties, « Assignee | is any of | 3 assignees ✕ », sous l'en-tête ; à droite, « Match all filters ».
- **En-têtes de groupe** (D3, D4) : sur toute la largeur, teintés, avec l'icône du statut, le nom et un compte (« 2 / 11 »).
- **Lignes** (D3, D4) : priorité, identifiant, statut, titre ; à droite les puces de label et de projet, avec un point ou une icône de couleur.
- **Popover Display** (D1, capture, environ 490px ~) : deux grandes tuiles List et Board avec icône ; « Grouping » et « Ordering » en listes déroulantes, avec un bouton de sens à côté de l'ordre ; interrupteurs « Order completed by recency », « Show sub-issues », « Show empty groups » ; puces « Display properties » (Priority, ID, Status, Labels, Project, Cycle, Due date, Created, Updated, Estimate, Links, Assignee), sans fond quand elles sont éteintes.
- **Tableau** (D2) : bascule liste/tableau à deux icônes, colonnes avec `+` et `⋯`, cartes avec l'avatar en haut à droite et une puce de label.
- **Inbox** (C2, image) : onglets en pilule avec un compte atténué (« Priority 4 », « Other 12 »), lignes sur deux lignes de texte, point bleu pour le non-lu, icône de statut et temps relatif à droite.

### Les options de Linear (D1, D2, D3, D5)

| Domaine | Ce que Linear propose |
|---|---|
| Regroupement | Statut, assigné, projet, priorité, cycle, label, issue parente, équipe, client, release, SLA, aucun ; sous-groupes (couloirs) |
| Ordre | Statut, manuel, priorité, création, mise à jour, échéance, nombre de liens ; sens inversable |
| Liste | Sous-issues, groupes vides, compte ou estimation par groupe, propriétés affichées, « Set as default », « Reset » |
| Filtres | `F`, opérateurs, ET/OU, filtre en langage naturel, filtres dans l'URL |
| Vues | Enregistrées (`Alt V`), favoris et dossiers de favoris, aperçu (`Espace`), abonnement à une vue |
| Clavier | `⇧ V` ouvre Display, `⌘ B` bascule en tableau, `T` replie un groupe, `O` puis `V`/`F` |
| Préférences | Page d'accueil, noms complets, premier jour de la semaine, émoticônes, Entrée ou `⌘ Entrée` pour envoyer, taille de police, curseur main, liens soulignés, thème clair et sombre choisis séparément, thèmes personnalisés |

### Ce qui n'a pas pu être lu

- `linear.app/docs/keyboard-shortcuts`, `/docs/themes`, `/docs/peek`, `/docs/issue-detail` et `/docs/editing-issues` répondent 404. Les raccourcis et les thèmes ci-dessus viennent des autres pages.
- Sans compte : Cmd+K, les menus contextuels, la fenêtre de création et les états de chargement de l'app connectée n'ont pas été vus. Les valeurs **~** du §5 restent des estimations.

## Les 10 décisions de style les plus structurantes

1. **Trois couches de variables** (primitives → thème → alias composant). Aucun composant ne lit un hex ; un thème, c'est une douzaine de variables.
2. **13px partout**, en Inter Variable avec les features `cv01` et `ss03`. Le 15px est réservé à l'éditeur et à Cmd+K, et la police est la même aux grandes tailles grâce à l'axe optique.
3. **Corps de texte en graisse 450**, pas 400 ; 500 pour l'UI active, 600 pour les titres, letter-spacing légèrement négatif.
4. **Dark par défaut, en gris neutres très proches** (`#09090a` → `#1d1e1f`). La profondeur vient des **bordures de 0,5px** et de liserés intérieurs, pas des ombres.
5. **Une seule couleur d'UI**, l'indigo `#5e69d1`. Les couleurs vives sont réservées aux statuts, aux labels et aux priorités.
6. **Quatre niveaux de texte** (titre, primaire, secondaire, tertiaire). L'inactif est gris, et rien n'est blanc pur hors titres.
7. **Shell en panneau inset** : sidebar de 244px fondue dans le chrome, contenu dans un panneau à radius 12px et bordure de 0,5px.
8. **Une grille de densité :** contrôles de 28px, lignes d'environ 36px, radius 6px pour tout ce qui se clique, 8px pour ce qui flotte, 12px pour les modales, pilule pour les onglets, les badges et les gros boutons.
9. **Hover instantané :** apparition en 0s, disparition en 150ms. Il est surligné en retrait de 8px dans les listes et désactivé sur tactile et pendant la navigation au clavier.
10. **Focus discret mais présent :** anneau accent de 1px uniquement sur `:focus-visible`. Les couches z-index sont nommées et fixes (popover 600, Cmd+K 650, dialog 700, tooltip 1100).
