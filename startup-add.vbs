' TinyMouse - agregar al arranque de Windows.
' Crea un lanzador llamado tinymouse.vbs en la carpeta Inicio del usuario.
' Ese lanzador inicia TinyMouse.exe sin ventana.
' No usa registro, no pide administrador y no muestra ninguna interfaz.

Option Explicit
On Error Resume Next

Dim fso, shell, appDir, exePath, startupDir, target, content, stream, quote

Set fso = CreateObject("Scripting.FileSystemObject")
Set shell = CreateObject("WScript.Shell")
If fso Is Nothing Or shell Is Nothing Then
    WScript.Quit 1
End If

appDir = fso.GetParentFolderName(WScript.ScriptFullName)
exePath = fso.BuildPath(appDir, "TinyMouse.exe")
If Not fso.FileExists(exePath) Then
    WScript.Quit 1
End If

startupDir = shell.SpecialFolders("Startup")
target = fso.BuildPath(startupDir, "tinymouse.vbs")

' Genera un VBS minimo. Chr(34) evita problemas de comillas en la ruta.
quote = Chr(34)
content = _
    "' TinyMouse startup launcher (generado por startup-add.vbs)." & vbCrLf & _
    "Option Explicit" & vbCrLf & _
    "On Error Resume Next" & vbCrLf & _
    "Dim shell" & vbCrLf & _
    "Set shell = CreateObject(" & quote & "WScript.Shell" & quote & ")" & vbCrLf & _
    "shell.Run Chr(34) & " & quote & exePath & quote & " & Chr(34), 0, False" & vbCrLf

Err.Clear
Set stream = fso.CreateTextFile(target, True, True)
If Err.Number <> 0 Then
    WScript.Quit 1
End If

stream.Write content
If Err.Number <> 0 Then
    stream.Close
    WScript.Quit 1
End If
stream.Close
WScript.Quit 0
