# MSI : choix « pour moi » / « pour tous les utilisateurs » — design

## Intention
Donner à l'installeur de Reliure un comportement professionnel : comme les logiciels
du commerce, il doit pouvoir s'installer pour tous les comptes du PC, dans
`Program Files`, avec l'invite UAC de Windows. Aujourd'hui le MSI est uniquement
« par utilisateur » : il ne demande jamais l'élévation et ne peut pas aller dans
`Program Files`.

## Approches envisagées
- **A. Choix à l'installation (retenue)** : écran « Pour tous les utilisateurs »
  (Program Files, UAC) ou « Pour moi seulement » (%LOCALAPPDATA%\Programs, sans droits).
- **B. Toujours pour tous les utilisateurs** : plus simple, mais impose les droits
  administrateur à tout le monde.
- *Écartée* : recopier l'exe via un utilitaire élevé lors des mises à jour : l'entrée
  « Applications installées » garderait l'ancienne version, ce qui n'est pas propre.

## Installeur (wix/Reliure.wxs)
- Paquet à double usage (`Scope="perUserOrMachine"`) avec les écrans `WixUI_Advanced`
  en français : contrat (inchangé, `wix/Licence.txt`) → choix de portée → dossier
  (modifiable) → installation.
- **Par défaut : « Pour tous les utilisateurs »** (mon choix, c'est l'usage courant des
  installeurs professionnels). Le bouton « Installer » porte le bouclier UAC.
- Dossier : `Program Files\Reliure` (tous) ou `%LOCALAPPDATA%\Programs\Reliure` (moi),
  via la redirection standard de Windows (`ProgramFiles64Folder` + `MSIINSTALLPERUSER`).
- Raccourci du menu Démarrer dans le menu commun ou dans celui de l'utilisateur.
- Éditeur KOUAME, icône, contrat : inchangés.
- Le MSI note le dossier d'installation et la portée dans le registre
  (`HKMU\Software\KOUAME\Reliure`, c.-à-d. HKLM pour tous, HKCU pour moi).
- Mise à niveau majeure conservée : un nouveau MSI remplace l'ancien dans la même portée.

## Mises à jour intégrées (src/update.rs, src/bin/reliure/main.rs)
- **Appli installée par le MSI** (dossier de l'exe = dossier noté au registre) :
  la mise à jour télécharge `Reliure-<version>.msi` depuis la release, vérifie son
  SHA-256 (`Reliure-<version>.msi.sha256`) s'il est publié, puis lance
  `msiexec /i <msi>` avec la même portée (`ALLUSERS=1`, ou `ALLUSERS=2 MSIINSTALLPERUSER=1`)
  et ferme Reliure. Windows affiche l'UAC si besoin ; l'installeur redémarre l'appli
  à la fin (case « Lancer Reliure » sur le dernier écran).
- **Exe lancé hors MSI** (portable, `cargo build`) : comportement actuel inchangé
  (remplacement de `reliure.exe`).
- Une release sans MSI pour une appli installée → état « pas de fichier à installer »
  avec lien vers la page de la release (comportement actuel de `noasset`).
- Publication : joindre désormais aussi `Reliure-<version>.msi` (+ `.sha256`) ;
  README mis à jour.

## Non-objectifs
- Pas de signature de code (nécessite un certificat payant) : SmartScreen avertira
  toujours. À signaler dans le README comme étape suivante possible.
- Pas de raccourci bureau, pas de choix de fonctionnalités.

## Laissé au développeur
- Lecture du registre : petite dépendance `winreg` ou `windows-sys`.
- Textes de l'interface de mise à jour : réutiliser les clés existantes, ajouter
  au besoin une clé « l'installeur va s'ouvrir » dans les 10 langues.
- Vérification : construire le MSI, l'installer dans les deux portées et désinstaller,
  tests unitaires sur le choix exe/MSI et la construction de la ligne `msiexec`.
