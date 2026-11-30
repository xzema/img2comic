# Bouton « Accueil » — design court

## Intention
Pouvoir revenir à tout moment à l'écran d'accueil (« Dépôt ») de Reliure, au cas où
l'on se retrouve sur un écran non voulu — notamment au démarrage, quand l'appli rouvre
directement la file d'attente d'une source mémorisée.

## Approches envisagées
- **A. Masqué pendant la reliure** : plus sûr, « Annuler » existe déjà sur cet écran.
- **B. Visible pendant la reliure, avec confirmation en deux clics** — **retenue par
  l'utilisateur** : le bouton est disponible partout sauf sur l'accueil lui-même.

## Comportement
- Icône maison dans la barre de titre, juste avant la roue dentée ; infobulle et
  `aria-label` « Accueil », traduits dans les 10 langues (`i18n.js`, clé `app.home`,
  plus `app.homeConfirm` pour l'état armé).
- **Visible** sur File d'attente, Reliure en cours et Terminé ; **masquée** sur l'Accueil.
- **File d'attente / Terminé** : un clic = même effet que « Nouvelle file » : vide la
  liste, oublie la source mémorisée (`send("newQueue")`), affiche l'accueil. Réglages et
  fichiers déjà reliés intacts.
- **Reliure en cours** : même schéma que « Annuler » et « Réinitialiser l'application ».
  1er clic → bouton armé (style danger, infobulle « Annuler et revenir à l'accueil ? »),
  désarmement automatique après ~3 s. 2e clic → `send("cancel")` et drapeau
  `S.homeAfterCancel = true`. À la réception de `finished`, si le drapeau est levé :
  logique « Nouvelle file » au lieu de l'écran Terminé, puis drapeau remis à faux.
  Les volumes déjà finis restent écrits ; le volume en cours est abandonné (fichiers
  `.part` supprimés, comme pour une annulation normale).
- Pendant une annulation déjà en cours (`S.cancelling`), le bouton reste cliquable une
  fois pour lever le drapeau, sans renvoyer `cancel` deux fois.

## Contraintes / non-objectifs
- Aucun changement côté Rust : `newQueue` et `cancel` existent déjà dans `main.rs`.
- Pas de raccourci clavier (non demandé).
- Ne touche pas au bouton « Nouvelle file » existant de l'écran Terminé.

## Laissé au développeur (mes choix, modifiables)
- Icône maison au trait, même style que la roue (`stroke-width 1.7`, 16 px).
- Visibilité mise à jour dans `setScreen()` / `render()`.
- Textes : « Accueil » / « Annuler et revenir à l'accueil ? » en français, équivalents
  dans les 9 autres langues ; clé manquante → anglais (comportement existant).
- Mention dans le README (section Application).
