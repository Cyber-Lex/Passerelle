; Installation pour l'utilisateur courant : aucun droit d'administrateur demandé.
Unicode true
SetCompressor /SOLID lzma
!include MUI2.nsh
!include x64.nsh
!include WinVer.nsh
!define CLE "Software\Microsoft\Windows\CurrentVersion\Uninstall\Passerelle"
Name "Passerelle"
OutFile "../../dist/Passerelle-${VERSION}-windows.exe"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\Passerelle"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Passerelle"
VIAddVersionKey "CompanyName" "Cyber-Lex"
VIAddVersionKey "FileDescription" "Installation de Passerelle"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Cyber-Lex"
!define ICONE "../../crates/application/windows/passerelle.ico"
!define MUI_ICON "${ICONE}"
!define MUI_UNICON "${ICONE}"
!define MUI_FINISHPAGE_RUN "$INSTDIR\Passerelle.exe"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "French"

; Un fichier ouvert par une session en cours ne pourrait pas être remplacé.
!macro FERMEE un
; $0 = 1 si le fichier $2 est absent ou remplaçable
Function ${un}Libre
  StrCpy $0 1
  IfFileExists "$2" 0 fin
  ClearErrors
  FileOpen $3 "$2" a
  IfErrors 0 libre
  StrCpy $0 0
  Goto fin
  libre:
  FileClose $3
  fin:
FunctionEnd

Function ${un}Fermee
  encore:
  StrCpy $1 0
  attendre:  ; un auxiliaire de la 0.10 (gdbus.exe) s'arrête quelques secondes après la dernière fenêtre
  StrCpy $2 "$INSTDIR\Passerelle.exe"
  Call ${un}Libre
  StrCpy $2 "$INSTDIR\ucrt64\bin\libglib-2.0-0.dll"
  IntCmp $0 0 suite
  Call ${un}Libre
  IntCmp $0 0 0 fin fin
  suite:
  IntOp $1 $1 + 1
  Sleep 500
  IntCmp $1 40 0 attendre
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Passerelle est ouverte. Fermez-la, puis réessayez." /SD IDCANCEL IDRETRY encore
  SetErrorLevel 2
  Abort
  fin:
FunctionEnd
!macroend
!insertmacro FERMEE ""
!insertmacro FERMEE "un."

; N'efface que ce que l'installation a posé : jamais les sessions, ni un fichier ajouté à la main.
!macro EFFACER
  ; Dossiers de la 0.10, que cette version remplace
  RMDir /r "$INSTDIR\ucrt64"
  RMDir /r "$INSTDIR\usr"
  RMDir /r "$INSTDIR\application"
  RMDir /r "$INSTDIR\licences"
  RMDir /r "$INSTDIR\x11"
  RMDir /r "$INSTDIR\etc"
  RMDir /r "$INSTDIR\tmp"
  Delete "$INSTDIR\LISEZMOI.md"
  Delete "$INSTDIR\LISEZMOI.txt"
  Delete "$INSTDIR\LICENCE-OFL.txt"
  Delete "$INSTDIR\LICENCES-TIERCES.txt"
  Delete "$INSTDIR\Passerelle.exe"
  Delete "$INSTDIR\Desinstaller.exe"
!macroend

Function .onInit
  ${IfNot} ${AtLeastWin10}
    MessageBox MB_ICONSTOP "Passerelle demande Windows 10 ou 11, 64 bits." /SD IDOK
    Abort
  ${EndIf}
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "Passerelle demande Windows 10 ou 11, 64 bits." /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

Section "Passerelle" principal
  SectionIn RO
  Call Fermee
  !insertmacro EFFACER
  SetOutPath "$INSTDIR"
  File "/oname=Passerelle.exe" "${PROGRAMME}"
  File "LISEZMOI.txt"
  File "../../crates/application/polices/LICENCE-OFL.txt"
  File "../licences/LICENCES-TIERCES.txt"
  WriteUninstaller "$INSTDIR\Desinstaller.exe"
  CreateShortcut "$SMPROGRAMS\Passerelle.lnk" "$INSTDIR\Passerelle.exe"
  WriteRegStr HKCU "${CLE}" "DisplayName" "Passerelle"
  WriteRegStr HKCU "${CLE}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${CLE}" "Publisher" "Cyber-Lex"
  WriteRegStr HKCU "${CLE}" "URLInfoAbout" "https://github.com/Cyber-Lex/Passerelle"
  WriteRegStr HKCU "${CLE}" "DisplayIcon" "$INSTDIR\Passerelle.exe"
  WriteRegStr HKCU "${CLE}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${CLE}" "UninstallString" '"$INSTDIR\Desinstaller.exe"'
  WriteRegStr HKCU "${CLE}" "QuietUninstallString" '"$INSTDIR\Desinstaller.exe" /S'
  WriteRegDWORD HKCU "${CLE}" "EstimatedSize" ${TAILLE}
  WriteRegDWORD HKCU "${CLE}" "NoModify" 1
  WriteRegDWORD HKCU "${CLE}" "NoRepair" 1
SectionEnd

Section "Raccourci sur le Bureau" bureau
  CreateShortcut "$DESKTOP\Passerelle.lnk" "$INSTDIR\Passerelle.exe"
SectionEnd

Section "un.Passerelle"
  Call un.Fermee
  !insertmacro EFFACER
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Passerelle.lnk"
  Delete "$DESKTOP\Passerelle.lnk"
  DeleteRegKey HKCU "${CLE}"
SectionEnd
