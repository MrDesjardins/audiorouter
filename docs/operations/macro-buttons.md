# Use Macro Deck 3, Touch Portal or OpenDeck

The desktop macro app runs a Windows command on the same PC as AudioRouter.
Your phone or tablet can be the button surface. Only the desktop app needs
to launch programs with arguments. This gives you push buttons without an
Elgato device. The buttons send commands; they don't display live levels.

## Connect once

1. Open AudioRouter, save a route and check that **Play** works in the window.
   Under **API**, choose **This PC only**, start the API and copy its token.
2. Find `AudioRouter.ps1` beside the installed app, or use the
   [script from this checkout](../../tools/macros/AudioRouter.ps1). Open a
   terminal in that folder and run:

   ```powershell
   powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -File .\AudioRouter.ps1 -Action Setup
   ```

3. Paste the token at the hidden prompt and press Enter. The script saves it
   encrypted for your Windows account. Repeat Setup after changing the token.
   If your API uses a different port, append `-Port 18000` (your port) to
   Setup and every action. The default is 17891.

## Make a button

In **Macro Deck 3**, edit a button and select **System → Launch Application**.
In **Touch Portal**, add **Start / Run Application** to the button's
press event. If the launcher only
accepts files, create a Windows shortcut with the program and arguments below
as its Target, then have the button open that shortcut.

**Program:** `powershell.exe`

**Arguments** (replace the example path with the full path from step 2):

```text
-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy RemoteSigned -File "C:\Tools\AudioRouter.ps1" -Action PlayStop
```

In **OpenDeck → Run Command**, paste the whole command into **Key down**,
adjust the script path and leave **Key up** blank:

```text
powershell.exe -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy RemoteSigned -File "C:\Tools\AudioRouter.ps1" -Action PlayStop
```

Press once to play the selected saved session, again to stop. Bind only the
press, or the release will toggle it back. For another button replace
`-Action PlayStop` with one of these:

- `-Action Play` or `-Action Stop` for separate transport buttons.
- `-Action Mute`, `-Action Unmute` or `-Action ToggleMute` for global privacy mute.
- `-Action Toggle -Node "Voice EQ" -Setting bypass` to bypass or restore a tool.
- `-Action Set -Node "Mic gain" -Setting gainDb -Value -3.5` for a saved level preset.

Use the exact saved tool name or ID and the setting name shown by the API
request builder. Add `-SessionId "your-id"` to target a specific session for
playback or tool changes. Privacy mute always applies to all sessions.

If a button fails, run the command in a terminal without `-WindowStyle Hidden`.
Check that the API is running, that the port matches, and that AudioRouter has
device access for Play. HTTP 401 means you should repeat Setup. To disconnect,
delete `%LOCALAPPDATA%\AudioRouter\macro-17891.dpapi` (adjust the port) or
regenerate the API token to revoke all copies.
