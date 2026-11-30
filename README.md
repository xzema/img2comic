# Reliure / img2comic

Portage Rust des scripts Python `Convertir en CBR.py` et `Convertir en PDF - 2.py`,
avec une application de bureau.

Chaque **dossier d'images** devient un fichier `.cbz` ou `.pdf` portant son nom.
Les images (`webp`, `png`, `jpg`, `jpeg`, `tiff`, `jxl`) sont triées par nom, la
transparence est remplacée par un fond blanc, puis chaque page est encodée en JPEG.

## Compilation

```sh
cargo build --release
```

Deux exécutables dans `target/release/` :

| Fichier          | Rôle                                                        |
|------------------|-------------------------------------------------------------|
| `reliure.exe`    | Application de bureau (fenêtre, sans console)               |
| `img2comic.exe`  | Ligne de commande, même comportement que les scripts Python |

L'application utilise WebView2, déjà présent sous Windows 10/11.

### Installeur MSI

```powershell
dotnet tool install --global wix --version 5.0.2   # une seule fois
wix extension add -g WixToolset.UI.wixext/5.0.2    # une seule fois
wix extension add -g WixToolset.Util.wixext/5.0.2  # une seule fois
./wix/build-msi.ps1                                # -> target/release/Reliure-<version>.msi (+ .sha256)
```

Éditeur : KOUAME. Après le contrat, « Installer » installe **pour tous les utilisateurs**
dans `Program Files\Reliure` (invite UAC, bouclier sur le bouton) ; « Avancé » permet de
choisir **pour moi seulement** (`%LOCALAPPDATA%\Programs\Reliure`, sans droits administrateur)
et le dossier. Raccourcis dans le menu Démarrer et sur le bureau (ce dernier décochable
dans « Avancé »), case « Lancer Reliure » à la fin. Désinstallation par le raccourci
« Désinstaller Reliure » du dossier d'installation, ou depuis « Applications installées ». Le MSI n'est pas signé : SmartScreen
affiche un avertissement tant qu'il n'est pas signé avec un certificat de signature de code.

L'installeur affiche d'abord le contrat de licence, de confidentialité et d'exonération de
responsabilité, qu'il faut accepter pour installer. Son texte est dans `wix/Licence.txt`
(UTF-8 ; `#` titre, `##` section) et le script le convertit en RTF à chaque construction.

## Application « Reliure »

1. **Dépôt** : glissez un dossier dans la fenêtre ou cliquez « Choisir un dossier source… ».
   Le dossier lui-même (s'il contient des images) et chacun de ses sous-dossiers deviennent des volumes.
   Dans un volume, un seul sous-dossier est converti tel quel ; plusieurs sous-dossiers (chapitres)
   sont regroupés dans l'ordre naturel de leurs noms (« Chapitre 2 » avant « Chapitre 10 »), et leurs
   pages sont alors renumérotées dans le CBZ (001.jpg, 002.jpg…) pour que les liseuses les gardent dans l'ordre.
2. **File d'attente** : cochez les volumes et choisissez CBZ ou PDF. Les fichiers vides ou à
   l'en-tête illisible sont signalés. Cliquez le dossier de sortie pour le changer
   (par défaut : `Documents\Reliure` pour l'appli installée par le MSI, `<parent de la source>/CBZ`
   ou `/PDF` pour l'exécutable autonome). Le dossier se change aussi dans les Réglages,
   section « Enregistrement », qui permet de revenir au dossier par défaut.
   `Ctrl + Entrée` lance la reliure.
3. **Reliure en cours** : avancement chiffré, débit, temps restant, Pause / Annuler.
4. **Terminé** : récapitulatif, pages ignorées listées sous leur volume (« Localiser » les
   montre dans l'explorateur), « Réessayer », export du journal.

**Accueil** (icône maison de la barre de titre) : revient à l'écran de dépôt depuis la file
d'attente ou le récapitulatif, en oubliant la source. Pendant une reliure, un premier clic
l'arme et un second annule la reliure avant de revenir (les volumes déjà finis restent écrits).

**Réglages** (roue dentée) : qualité JPEG, recopie sans perte des JPEG déjà conformes,
JPEG XL conservé en CBZ, largeur plafonnée à 2048 px, volumes en parallèle,
vérification du fichier après écriture, abandon ou non à la première page illisible,
modèle de nom (`{dossier}` `{serie}` `{tome}` `{pages}` `{ext}`). Un changement s'applique
aux volumes pas encore commencés.

**Apparence** : thème *Système* (suit le mode clair/sombre de Windows, y compris quand il
change pendant que l'application est ouverte), *Clair* ou *Sombre*. La barre de titre,
le fond de la fenêtre et les icônes suivent le thème.

**Langue** : *Automatique* (langue de Windows) ou l'une des 10 langues des pays aux plus
grandes communautés de manga, manhwa, manhua, BD et comics — 日本語, 한국어, 简体中文,
English, Français, Bahasa Indonesia, Português (Brasil), Español, Deutsch, Italiano.
Les textes sont dans `src/bin/reliure/i18n.js` ; une clé manquante retombe sur l'anglais.

**Réinitialisation** : « Par défaut » (pied du panneau) remet les options de conversion ;
« Réinitialiser l'application » efface tous les réglages (dossiers, thème, langue, options)
après confirmation. Les fichiers déjà reliés ne sont jamais touchés.

Les réglages sont enregistrés à chaque modification dans `%APPDATA%\Reliure\settings.json`
et relus à l'ouverture.

## Mises à jour

L'application interroge la dernière *release* GitHub (au démarrage si l'option est
cochée, ou via « Rechercher »), télécharge le nouvel exécutable, vérifie son empreinte
SHA-256 si elle est publiée, remplace `reliure.exe` et redémarre.

Pour l'activer :

1. Indiquer le dépôt dans `Cargo.toml` : `repository = "https://github.com/<compte>/<dépôt>"`.
2. Pour chaque version : augmenter `version` dans `Cargo.toml`, compiler, puis publier une
   release dont le tag vaut `v<version>` avec ces fichiers joints :
   `reliure.exe` et `reliure.exe.sha256` (sortie de `sha256sum reliure.exe`), pour l'exécutable
   autonome ; `Reliure-<version>.msi` et `Reliure-<version>.msi.sha256` (produits par
   `wix/build-msi.ps1`), pour l'appli installée par le MSI. Celle-ci télécharge le nouveau MSI,
   se ferme, l'installe dans la même portée et le même dossier (barre de progression, UAC si
   installée pour tous), puis se relance.

Sans dépôt configuré, la section indique qu'aucune source n'est définie. La variable
d'environnement `RELIURE_UPDATE_URL` permet de pointer vers un autre flux au même format
(hébergement personnel, tests). Seul le HTTPS est accepté, sauf pour un flux local.

## Logo

La marque (« la tranche » : une tranche vermillon et trois feuilles en éventail) est
dessinée en Rust par `src/mark.rs`, sans fichier image :

- `build.rs` en génère `reliure.ico` (16 à 256 px) et l'intègre à `reliure.exe` ;
- la fenêtre utilise la version simplifiée à deux blocs dans la barre de titre
  (affichée sous 32 px) et la version complète sur tuile dans la barre des tâches,
  en variante sombre ou claire selon le thème ;
- l'en-tête de l'interface reprend la version simplifiée, en SVG.
Les fichiers sont écrits en `.part` puis renommés : rien d'incomplet ne reste en cas
d'erreur ou d'annulation.

## Ligne de commande

```sh
img2comic cbz                       # dossiers par défaut : ceux du script Python
img2comic cbz -i "C:/Scans/base" -o "C:/Scans/CBZ"
img2comic pdf -i "G:/Nouveau dossier/in2" -o "G:/Nouveau dossier/Out"
```

`cbr` fonctionne aussi comme alias de `cbz`. La ligne de commande garde le comportement
d'origine : tout est réencodé en JPEG qualité 95.

## Organisation du code

- `src/engine.rs`, `src/image_proc.rs`, `src/cbz.rs`, `src/pdf.rs` : moteur de conversion (bibliothèque).
- `src/main.rs` : ligne de commande.
- `src/bin/reliure/` : application — `main.rs` (fenêtre, messages avec l'interface),
  `run.rs` (fils de conversion, pause, annulation), `settings.rs`, `ui.html` (les écrans),
  `i18n.js` (traductions).
- `src/update.rs` : mises à jour (flux GitHub, téléchargement, remplacement de l'exécutable).

## Différences avec la version Python

- Conversion en parallèle ; plus de dossier `temp`.
- Le PDF accepte aussi les `.jxl`.
- Les images tronquées ou corrompues sont ignorées avec un message
  (Pillow essayait de les ouvrir quand même avec `LOAD_TRUNCATED_IMAGES`).
