' TinyMouse - quitar del arranque de Windows.
' Elimina el lanzador tinymouse.vbs de la carpeta Inicio del usuario.
' No usa registro, no pide administrador y no muestra ninguna interfaz.

Option Explicit
On Error Resume Next

Dim fso, shell, target

Set fso = CreateObject("Scripting.FileSystemObject")
Set shell = CreateObject("WScript.Shell")
If fso Is Nothing Or shell Is Nothing Then
    WScript.Quit 1
End If

target = fso.BuildPath(shell.SpecialFolders("Startup"), "tinymouse.vbs")

If fso.FileExists(target) Then
    fso.DeleteFile target, True
End If
WScript.Quit 0
