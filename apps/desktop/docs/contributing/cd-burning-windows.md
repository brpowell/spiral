# Testing CD burning on Windows

The Windows drive code was written without a Windows burner at hand. Until this list has been worked through on a real drive, treat burning there as unproven.

## Get a build

Installers leave burning off. Run the **Test build** workflow from the Actions tab: pick the branch, tick **Windows x64** (or ARM64) and **CD burning**, and untick the rest. Install the `.exe` from the artifact; it is unsigned, so SmartScreen warns about it.

A debug build from source (`npm run tauri dev`) has burning on already.

Before starting Spiral, have it log every command it sends to the drive:

```bat
setx SPIRAL_CD_BURN_TRACE 1
```

Sign in with an ordinary account and don't run Spiral as administrator: that it works without is part of the test.

## Checklist

You need two blank CD-Rs, one of them spare. Steps 1 to 5 keep the laser off, so one disc does for all of them; step 6 uses it up. Stop at the first step that fails.

Make a list of about ten minutes, with at least three tracks, two of which run into each other. In the burn options turn on **Test burn first** and **Verify after burning**.

**When a test burn is over, the real burn starts by itself.** In steps 2 to 5, act while the screen still says it is testing.

1. **Detect.** Put in a blank CD-R. The drive shows a blank disc and offers to burn, without a note that it can't do gapless or CD-Text. This can take a minute.
2. **Test burn and cancel.** Start the burn. Once it is testing tracks, try the drive in File Explorer and press its eject button: neither may disturb the test or open the tray. Then cancel. The button opens the drive again, and the disc still shows as blank.
3. **Quit.** Start again and quit Spiral while it is testing. It asks first, then closes. The button opens the drive.
4. **Kill.** Start again and end Spiral in Task Manager while it is testing. The button opens the drive, if need be after a minute. When Spiral is back, the disc still shows as blank.
5. **Shut down and sign out.** Save your work in other programs. Start again and choose Restart while it is testing. Windows says that Spiral is burning a CD and waits. Go back, and the test is still running. Do the same with Sign out, and once more with Spiral in skin mode. Cancel the burn, then sign out: nothing holds it up now.
6. **Real burn (uses up the disc).** Start again and let it run to the end. After the test it goes on by itself, or asks for the disc if the drive had to push it out. All three checks pass: tracks, track names and audio.
7. **Afterwards.** Without reloading the disc, Spiral shows its tracks and names, and plays it without a gap. Windows may show AutoPlay. File Explorer opens the disc. Eject works from Spiral and with the button. If you can, play the disc in a CD player.

## Without a burner

Step 5 also works with the simulated drive of a debug build (`npm run tauri dev`): **Developer > CD Burner > Insert Blank CD**, with **Fast Burns** off.

## If something fails

Collect:

- **View > Activity Logs**, exported with **Export logs…**. It has every command, the drive's answers, and what Windows said when it refused.
- The step, the message on screen, the drive's name and whether it is USB or built in.
- Whether another program had the drive open (iTunes, a virtual drive, a backup or antivirus tool).
- For a drive that Spiral can't take over: whether Windows' own **Burn to disc** works, and whether running Spiral as administrator changes anything.

Turn the logging off again with:

```bat
reg delete HKCU\Environment /v SPIRAL_CD_BURN_TRACE /f
```
