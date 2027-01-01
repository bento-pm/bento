# L'identité de Bento

Écrit le 2026-12-31. [`linear-style.md`](linear-style.md) dit comment Linear est fait, et reste la référence pour la géométrie. Cette page dit où Bento en était, ce qui lui manquait, la direction choisie pour qu'il ait un visage à lui, et ce qui est fait. Les tokens sont dans [`theme.rs`](../../crates/bento-app/src/theme.rs), qui fait foi.

## 1. Où Bento en était

Captures du 2026-12-31 sur une instance locale, avec l'espace de démonstration de `scripts/readme-shots`, à 1440×900 et 390×844, en dark et en light. Elles sont dans [`shots/`](shots/) sous le nom `before-*`.

Bento reprenait déjà la géométrie de Linear : panneau inset, sidebar de 244px, lignes de 36px, onglets en pilule, hover instantané, Cmd+K. Ce qui le séparait de Linear tenait en trois choses.

- **Il n'avait pas de couleur à lui.** Les gris et l'indigo `#5e69d1` étaient ceux du relevé. À l'écran, rien ne disait « Bento » en dehors du logo de la page de connexion.
- **Il avait peu de réglages.** Le thème (système, clair, sombre), la langue et les raccourcis d'une lettre. Linear laisse choisir l'accent, le contraste, la taille du texte et la page d'accueil ([`linear-style.md` §9](linear-style.md#9-complément-du-2026-12-31--vidéos-changelog-et-docs), D5).
- **Ses listes disaient moins.** Aucun filtre actif n'était visible : le bouton Filter changeait de fond, c'est tout. L'ordre ne s'inversait pas, les groupes vides ne se montraient pas, la sidebar ne se repliait pas, et ni `F`, ni `⇧ V`, ni `⌘ B` ne faisaient quoi que ce soit.

## 2. Les écarts, par impact

| # | Écart avec Linear | Impact | État |
|---|---|---|---|
| 1 | Pas de palette propre : mêmes gris, même indigo | Tous les écrans | Fait (§3) |
| 2 | Accent, contraste et densité non réglables | Tous les écrans | Fait |
| 3 | Filtres actifs invisibles dans la liste | Liste, tableau, vues | Fait : puces avec croix |
| 4 | Ordre non inversable, groupes vides cachés | Liste | Fait, gardé par appareil |
| 5 | `F`, `⇧ V` et `⌘ B` absents | Clavier | Fait, et listé sous `?` |
| 6 | Sections de la sidebar non repliables | Sidebar | Fait, gardé par appareil |
| 7 | Rien pour couper les animations dans l'app | Accessibilité | Fait : réglage, en plus du système |
| 8 | Regroupement par projet, cycle ou label ; sous-groupes | Liste | Fait, côté client (§6) |
| 9 | Favoris, aperçu d'une issue (`Espace`), repli d'un groupe (`T`) | Liste, sidebar | Fait, favoris gardés par appareil |
| 10 | Filtres ET/OU et opérateurs (« is not », « before ») | Filtres | Fait : groupes de conditions (ADR-0052) |
| 11 | Thèmes clair et sombre choisis séparément, taille du texte, page d'accueil | Préférences | Fait : un accent par thème, quatre tailles, quatre pages |
| 12 | Panneau de propriétés repliable sur la page d'une issue | Détail | Fait : le panneau se replie en bandeau |
| 13 | Même composition que Linear : un seul panneau, des filets entre les groupes | Liste, tableau, issue | Fait (§3, « La boîte ouverte ») |

## 3. La direction : une boîte laquée, du riz, une umeboshi

Le logo de Bento est une boîte à compartiments, avec dans le plus grand un rond rouge : une prune salée posée sur le riz. L'identité part de là, plutôt que d'une couleur choisie au hasard.

- **Des gris chauds.** La boîte est en laque, le riz est blanc cassé : les neutres tirent vers le brun, de `#0b0a09` à `#201f1d` en sombre et de `#f2f0ec` à `#fdfcfa` en clair. C'est aussi là que Linear est allé en mars 2026 (gris « plus chaud et moins saturé », C1), mais Bento va plus loin dans le chaud et reste reconnaissable à côté.
- **Un accent umeboshi, `#d5383e`.** C'est le rouge du logo. Il sert à peu de choses : l'anneau de focus, un interrupteur allumé, le point du non-lu, la teinte d'une sélection. Une prune par boîte.
- **Le bouton principal est à l'encre, pas à l'accent.** Avec un accent rouge, un bouton rouge se lirait comme une action dangereuse. Le bouton principal prend donc la couleur du texte (clair sur sombre, sombre sur clair), et le rouge plein reste au seul bouton de danger.
- **L'accent se choisit.** Huit couleurs, nommées d'après ce qu'on met dans une boîte : Umeboshi, Indigo (celui d'avant), Matcha, Ciel, Kabocha, Sakura, Nasu, Graphite. Chacune porte un texte lisible à 4,5:1 et se voit comme trait à 3:1 sur les trois surfaces, en clair et en sombre.
- **Le contraste se règle.** Un interrupteur fonce les bordures et éclaircit le texte secondaire : c'est la troisième entrée des thèmes de Linear (base, accent, contraste), donnée directement.
- **La densité se règle.** Lignes de 36px (confortable) ou de 30px (compacte).

### La boîte ouverte

Le premier lot changeait les couleurs et gardait la composition de Linear : un grand panneau arrondi, des filets entre les groupes. Côte à côte, la liste d'avant et celle d'après se confondaient. Le second lot reprend la composition, à partir du logo lui-même.

- **Une page est une boîte, ses parties sont des compartiments.** Il n'y a plus de panneau unique : chaque partie est une case arrondie (10px) posée sur la laque, séparée des autres par une gouttière de 6px (`GUTTER`). L'en-tête et la barre d'outils font une case ; **chaque groupe de la liste en fait une**, avec son titre pour couvercle ; chaque colonne du tableau en est une, et les cartes sont ce qu'on y range ; sur une issue, l'en-tête, le texte et les propriétés sont trois cases. Aucun filet ne sépare plus deux groupes : c'est le vide qui le fait.
- **La densité ne bouge pas.** Une ligne fait toujours 36 ou 30px ; un groupe coûte 6px de gouttière de plus qu'avant, pas davantage.
- **Les chiffres sont en mono.** Identifiants (`APP-12`) et compteurs passent en IBM Plex Mono (`TAG`), comme l'étiquette collée sur une boîte. Les titres de groupe et de colonne passent en gras, le titre de la page en 15px.
- **L'encre marque le choix, la prune marque le lieu.** L'onglet actif est un tampon à l'encre (la couleur du bouton principal), plus une pastille grise cerclée. Dans la sidebar, la page où l'on est porte un trait de l'accent sur son bord.
- **L'état vide est une boîte vide.** Le dessin du logo, avec l'icône à la place de la prune et deux petites cases à côté.
- **La connexion est une case** seule au milieu de la laque.
- **Les interrupteurs sont à plat.** Le bouton du kit Rune, ombré et cerclé comme celui de macOS, se lisait comme une tache grise une fois éteint.

Ce qui ne change pas : la police (Inter Variable, IBM Plex Mono), les rayons des contrôles, le hover, les couleurs des statuts et des priorités, et la colonne des réglages à 960px.

### Urushi

Le troisième lot garde la boîte et la calme. La proposition complète, ses maquettes et ses jetons sont dans `docs/design/branding-2027/` (direction A, avec deux greffes). Il remplace, dans ce qui précède, tout ce qu'il contredit.

- **Plus aucune bordure autour d'une case.** Trois surfaces emboîtées disent où une chose finit : la laque (`chrome`), le plateau (`sub` : couvercle d'un groupe, colonne du tableau, panneau des propriétés, cadre des réglages) et ce qu'on y pose (`card` : lignes d'une liste, cartes). Une bordure reste à ce qui flotte (menu, fenêtre) et au champ où l'on tape.
- **La prune ne marque que ce qui attend.** Le point du non-lu, et rien d'autre. L'anneau de focus, la sélection, un interrupteur allumé et une case cochée passent à l'encre (`focus`, `selected`, `primary`). Le trait de la sidebar et le tampon de l'onglet actif disparaissent : l'endroit où l'on est se lit à un ton de plus.
- **Un cadre veut dire « rempli ».** Une propriété vide est un mot gris et son icône ; remplie, elle prend un fond. Un label est un point et son nom.
- **Un seul gras par zone.** Le titre d'une issue dans une liste ou sur une carte est en 450, celui d'un groupe en 500.
- **Les rayons suivent l'emboîtement** : 4 (coche), 7 (contrôle), 10 (carte, menu), 13 (plateau), 14 (fenêtre). La connexion prend ceux du reste : plus de pilule.
- **Greffe « Grille »** : le journal d'un agent a son heure en mono à gauche, et son état est un point et un mot de couleur (au travail, attend, fini, échoué), les seules couleurs de la page avec la prune.
- **Greffe « Papier »** : menus et fenêtres grandissent depuis 98 % en 120 ms ; un choix entre deux ou trois valeurs (thème, densité) est une rangée de segments, pas une liste.

## 4. Ce qui est fait

| Quoi | Où |
|---|---|
| Palette chaude, `Accent`, `Density`, `Look`, tokens `primary*` et `accent_tint` | `theme.rs` |
| Les tests de contraste passent sur les 32 apparences (2 thèmes × 8 accents × contraste) | `theme.rs`, module `tests` |
| Accent, contraste, densité, animations : gardés par appareil (cookie sur le web, `Prefs` sur le bureau) | `preference.rs`, `state.rs` |
| Carte « Apparence » des préférences | `settings.rs` |
| Bouton principal à l'encre | `ui.rs`, `login.rs`, `members.rs`, `settings.rs` |
| Ordre inversé, groupes vides, ligne cochée teintée de l'accent | `list.rs`, `issues.rs` |
| Menu des filtres, puces des conditions et de leurs groupes | `filters.rs` |
| Sections repliables de la sidebar ; `F`, `⇧ V`, `⌘ B` | `ui.rs`, `shell.rs`, `shortcuts.rs` |

| Cadre ouvert, `tile`, `corners`, `GUTTER`, `TAG` ; onglet à l'encre, trait de la sidebar, état vide en boîte, interrupteurs à plat | `ui.rs`, `theme.rs` |
| Liste en compartiments, titres de groupe repliables (clic ou `T`), sous-groupes, regroupement par projet, cycle et label | `list.rs`, `issues.rs` |
| Tableau en compartiments | `board.rs` |
| Issue en trois cases, panneau de propriétés repliable | `issue.rs` |
| Aperçu d'une issue avec `Espace`, favoris (étoile de l'en-tête, section de la sidebar) | `list.rs`, `shell.rs`, `ui.rs` |
| Un accent par thème, taille du texte (`cx.zoom`), page d'accueil | `settings.rs`, `state.rs`, `preference.rs`, `lib.rs` |
| Connexion dans une case | `login.rs` |

Captures après : `shots/after-*`. `after-list-matcha-compact-contrast.webp` montre un autre accent, la densité compacte, le contraste renforcé et des sous-groupes par priorité. Toutes ont été refaites après le second lot ; `before-list-desk-dark` et `after-list-desk-dark` se lisent côte à côte.

## 5. Vérifications

- **Contraste :** par les tests de `theme.rs`, pour chaque texte sur chaque surface (4,5:1) et chaque trait (3:1), sur les 32 apparences.
- **Thèmes et tailles :** captures en dark et en light, à 1440×900 et 390×844, de la liste, du tableau, d'une issue et des préférences.
- **Clavier :** `⇧ V`, `F`, l'interrupteur de l'ordre et celui des groupes vides essayés dans le navigateur ; le reste par les tests de `tests.rs`. La cible de la croix d'une puce fait 24px, comme l'exige l'audit d'accessibilité des tests.
- **`prefers-reduced-motion` :** Rune reprend la préférence du système à chaque image, sans code dans Bento ; le réglage « Réduire les animations » la force. Vérifié par un test. À l'écran, un menu met 80ms à paraître : une capture ne départage pas les deux réglages, et l'œil d'une personne reste à passer dessus.
- **Second lot, dans le navigateur :** `⌘ B` bascule la liste en tableau et revient ; `J` puis `Espace` montre l'aperçu, `Échap` le ferme ; `T` replie le groupe de la ligne du clavier, et le compteur de la barre garde le total ; `⇧ V` montre « Sous-groupes ».
- **Interrupteurs éteints :** ce n'était pas une capture prise en pleine animation mais le dessin du kit (dégradé et liseré sur un bouton gris). Corrigé par `SwitchLook::flat`.
- **Poids du wasm :** 4 959 531 octets avec brotli, pour une limite de 5 084 000 (`task app:web:size`).
- **Anneau de focus de la liste :** il passait sous les lignes une fois les groupes séparés ; il entoure maintenant les compartiments, dans la gouttière.

## 6. Limites connues

Ce qui demande le serveur, et n'est donc pas fait :

| Quoi | Ce qu'il faudrait |
|---|---|
| Des favoris qui suivent le compte d'un appareil à l'autre | Une table des favoris par membre et ses routes ; ils tiennent aujourd'hui dans une préférence de l'appareil, vingt au plus |
| Le nom d'un favori qui pointe une vue ou un projet | Vient avec la table ci-dessus : l'appareil ne garde que l'adresse, et nomme l'issue par son identifiant, l'équipe par son nom, le reste par son type |

Côté client :

- Le regroupement par label prend le premier label de l'issue ; les groupes par projet, cycle et label sont rangés par identifiant, pas par nom.
- Le regroupement par cycle n'est pas offert en sous-groupe (les cycles ne sont lus que pour l'équipe affichée).
- L'aperçu montre le début de la description en texte brut, sans rendu Markdown, et ne s'édite pas.
- Le thème séparé clair/sombre porte sur l'accent ; le contraste et la densité valent pour les deux.
- L'ordre inversé, les groupes vides et les sous-groupes sont gardés par appareil dans les listes. Une vue enregistrée a les siens, avec son regroupement : la quitter rend ceux de l'appareil.
- Une application installée avant les groupes de conditions ne lit plus les vues : le serveur lui dit de se mettre à jour, et elle l'affiche (ADR-0052).
- Les groupes vides ne valent que pour le regroupement par statut.
- Le logo et les favicons n'ont pas changé : ils portaient déjà la prune.
