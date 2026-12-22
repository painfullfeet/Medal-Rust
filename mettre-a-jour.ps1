# Compile la version finale en douceur, refait l'installateur, puis met à jour l'appli installée.
# L'appli ouverte se ferme proprement (elle finit ses vidéos) et se relance toute seule.
param([switch]$SansInstaller)
(Get-Process -Id $PID).PriorityClass = 'Idle'
Set-Location $PSScriptRoot
$exe = 'target\release\clip_saver.exe'
# Windows refuse d'écraser un programme ouvert, mais accepte de le renommer.
if (Test-Path "$exe.ancien") { Remove-Item "$exe.ancien" -ErrorAction SilentlyContinue }
if (Get-Process clip_saver -ErrorAction SilentlyContinue) { Move-Item $exe "$exe.ancien" -Force }
# Sans ça, le programme contiendrait le chemin du dossier personnel, donc le nom du compte Windows.
$env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$env:USERPROFILE=~", '-Clink-arg=/PDBALTPATH:%_PDB%') -join [char]0x1f
cmd /c "cargo build --release -j 2 --message-format short 2>&1"
if ($LASTEXITCODE -ne 0) { "La compilation a échoué : rien n'est installé."; exit 1 }
$sortie = Join-Path (Split-Path $PSScriptRoot) 'installateur'
New-Item -ItemType Directory -Force $sortie | Out-Null
Remove-Item "$sortie\Installer Enregistreur de clips.exe" -ErrorAction SilentlyContinue
Copy-Item $exe "$sortie\Installer Medal Rust.exe" -Force
if ($SansInstaller) { "Installateur prêt : $sortie"; exit 0 }
Copy-Item $exe 'target\Mise a jour Medal Rust.exe' -Force
$avant = @(Get-Process 'Medal Rust' -ErrorAction SilentlyContinue).Id
# Par l'Explorateur : l'installation se fait alors dans le vrai dossier de l'utilisateur.
explorer.exe (Resolve-Path 'target\Mise a jour Medal Rust.exe').Path
$cible = "$env:LOCALAPPDATA\Programs\Medal Rust\Medal Rust.exe"
$voulu = (Get-FileHash $exe).Hash
for ($i = 0; $i -lt 130; $i++) {
    Start-Sleep 1
    if ((Test-Path $cible) -and (Get-FileHash $cible).Hash -eq $voulu -and (Get-Process 'Medal Rust' -ErrorAction SilentlyContinue | Where-Object { $avant -notcontains $_.Id })) { "Installé et relancé : $cible"; exit 0 }
}
"L'appli installée n'a pas été mise à jour."; exit 1
