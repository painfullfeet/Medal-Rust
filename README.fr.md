<div align="center">

<img src="assets/icone.png" alt="Logo de Medal Rust" width="96">

# Medal Rust

**Il vient de se passer un truc génial ? Appuie sur F8, c'est sauvé.**

Enregistreur de clips de jeu gratuit et open source pour Windows 10 et 11, écrit en Rust.<br>
Sans compte, sans pub, sans envoi : tes clips restent sur ton PC.

[![Version](https://img.shields.io/github/v/release/painfullfeet/Medal-Rust?include_prereleases&label=Version&color=c96a3b)](https://github.com/painfullfeet/Medal-Rust/releases)
![État : bêta](https://img.shields.io/badge/%C3%89tat-b%C3%AAta-c96a3b)
![Windows 10 | 11](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4)
[![Licence GPL-3.0](https://img.shields.io/badge/Licence-GPL--3.0-blue)](LICENSE)

[Télécharger pour Windows](https://github.com/painfullfeet/Medal-Rust/releases)

[English](README.md) · **Français**

</div>

<br>

<p align="center">
  <img src="docs/screenshots/bibliotheque.png" alt="Bibliothèque de clips" width="820">
</p>

> [!NOTE]
> **C'est une bêta.** Elle marche, mais elle n'a été testée que sur un seul PC pour l'instant.
> Si quelque chose cloche, dis-le dans les [Issues](https://github.com/painfullfeet/Medal-Rust/issues).

## Ce que ça fait

Medal Rust garde les derniers instants de ton écran en mémoire. Quand tu appuies sur `F8`, il en fait une vidéo. Avant ça, rien n'est écrit sur le disque.

- **Clips instantanés** : de 15 secondes à 5 minutes en arrière. Rappuie et tu obtiens un autre clip entier.
- **Enregistrements longs** : tout l'écran, un jeu ou une seule fenêtre, à choisir sur des aperçus en direct.
- **Sons séparés** : le jeu, ton micro et Discord ont chacun leur piste, pour régler leur volume après coup.
- **Voix plus claire** : bruit et écho du casque supprimés, volume constant, jeu baissé quand tu parles.
- **Bibliothèque** : recherche, favoris, albums, corbeille, et une limite d'espace que tu choisis.
- **Lecteur** : découpe sans perte, ralenti, image par image, plein écran.
- **Montage** : assemble plusieurs clips, ajoute du texte, un zoom, et change la vitesse.
- **Partage** : fichiers de 20, 50 ou 100 Mo, en vertical ou en carré, en H.264, H.265 ou GIF, copiés et prêts à coller.
- **Toujours là** : fermer la fenêtre continue de filmer, depuis l'icône près de l'heure.
- **Ton style** : 4 thèmes et 5 couleurs calmes.

## Captures

<p align="center">
  <img src="docs/screenshots/lecteur.png" alt="Lecteur" width="49%">
  <img src="docs/screenshots/montage.png" alt="Montage" width="49%">
</p>
<p align="center">
  <img src="docs/screenshots/partage.png" alt="Partage" width="49%">
  <img src="docs/screenshots/reglages.png" alt="Réglages" width="49%">
</p>

<sub>Les jeux montrés ont été inventés pour ces captures.</sub>

## Installation

1. Télécharge `Installer-Medal-Rust-x.y.z.exe` sur la [page des versions](https://github.com/painfullfeet/Medal-Rust/releases) (environ 20 Mo). Garde le nom du fichier : c'est lui qui ouvre l'installateur.
2. Lance-le et suis les étapes. Pas besoin des droits d'administrateur.
3. L'appli s'installe pour ton compte Windows seulement, dans `%LOCALAPPDATA%\Programs\Medal Rust`.

Si Windows affiche « Windows a protégé votre ordinateur », clique sur **Informations complémentaires** puis **Exécuter quand même**. Ça arrive aux logiciels gratuits sans certificat payant. Tu peux comparer le fichier avec le SHA-256 publié avec chaque version : `Get-FileHash .\Installer-Medal-Rust-x.y.z.exe`.

**Mettre à jour** : lance l'installateur de la nouvelle version. Tes clips et tes réglages sont gardés.<br>
**Désinstaller** : Paramètres de Windows, Applications, Medal Rust, Désinstaller.

## Utilisation

| Touche | Action |
|---|---|
| `F8` | Sauver les derniers instants |
| `Pause` | Lancer ou arrêter un enregistrement long |
| `Espace` | Lire ou mettre en pause, dans le lecteur et le montage |
| `S` | Couper à cet instant, dans le montage |

Les deux premières marchent en plein jeu et se changent dans les réglages. Les clips sont dans `Vidéos\Clips`, les fichiers partagés dans `Vidéos\Clips\Partages`.

## Vie privée et anti-triche

- L'appli ne se connecte jamais à Internet : pas de compte, pas de statistiques, pas d'envoi automatique.
- Elle n'injecte rien dans les jeux et ne lit jamais leur mémoire. Elle utilise la capture d'écran normale de Windows.
- Les jeux sont reconnus grâce à la liste que Windows tient déjà, et aux dossiers des boutiques de jeux.

## Limites connues de la bêta

- Interface en français seulement.
- Testée sur Windows 10 avec une carte NVIDIA. Les autres devraient marcher, sinon choisis le processeur dans les réglages.
- Pas encore vérifié : les jeux en plein écran exclusif, plusieurs écrans, et de longues sessions avec de vrais appels Discord.
- Sur Windows 10, un liseré jaune peut entourer la fenêtre filmée. Il n'est pas dans la vidéo.
- Le H.265 demande l'extension HEVC du Microsoft Store sur certains PC. Le H.264 se lit partout.

## Compiler

Il faut Windows 10 ou 11 et [Rust](https://rustup.rs).

```powershell
git clone https://github.com/painfullfeet/Medal-Rust.git
cd Medal-Rust
cargo test
cargo run --release
```

L'installateur est le programme lui-même : une copie de `target\release\clip_saver.exe` dont le nom commence par `Installer` ouvre l'installateur.

## Crédits et licence

Fait par **Painfullfeet**, avec l'aide de [Claude](https://claude.ai), l'assistant d'Anthropic. Les bibliothèques utilisées et leurs licences sont dans le [README anglais](README.md#credits-and-licence).

Medal Rust est un logiciel libre sous [licence GNU GPL v3](LICENSE).

Medal Rust est un projet personnel indépendant. Il n'est ni affilié à Medal (medal.tv) ou à Discord, ni soutenu par eux, et ne contient aucun de leur code. Les marques appartiennent à leurs propriétaires.
