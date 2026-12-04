// A script's setCvar of a serverinfo or systeminfo dvar mid-level against
// getstatus, the console's serverinfo and a client's configstrings 0 and 1
// (cod2-protocol.md 15.4.1.5). An rcon `set probe_case <case>` makes the
// running script do one set within a frame and log it:
//   ff    setCvar("scr_friendlyfire", "1")
//   ffi   setCvar("scr_friendlyfire", "1", true), the value unchanged
//   al    setCvar("g_antilag", "0")
//   kci   setCvar("scr_killcam", "1", true), a dvar no one made yet
//   kc0   setCvar("scr_killcam", "0", true)
//   dcc   setCvar("sv_disableClientConsole", "1")
//   pi    setCvar("probe_info", "1", true), sorted ahead of sv_cheats
//   ui    setCvar("ui_probe", "1", true), sorted past it
//   kc1   setCvar("scr_killcam", "1")
//   uip   setCvar("ui_probe", "2")
//   al1   setCvar("g_antilag", "1")
//   COD2_HOME=<fresh abs path, no +> RCON='<the made by line's>' \
//   CLIENT='<spectate> 127.0.0.1:$PORT --secs <n>' PROBE_UNTIL='PROBE done' \
//   tools/run_probe_cod2_gsc.sh crates/cod2/tests/fixtures/dvars/probe_serverinfo.gsc
main()
{
	level.callbackStartGameType = ::startGameType;
	level.callbackPlayerConnect = ::nothing;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::nothing;
	level.callbackPlayerKilled = ::nothing;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

nothing(a, b, c, d, e, f, g, h, i, j)
{
}

startGameType()
{
	game["state"] = "playing";
	thread watch();
	thread done();
}

done()
{
	wait 1;
	logPrint("PROBE done\n");
}

watch()
{
	for(;;)
	{
		wait 0.05;
		c = getCvar("probe_case");
		if(c == "")
			continue;
		setCvar("probe_case", "");
		if(c == "ff")
			setCvar("scr_friendlyfire", "1");
		else if(c == "ffi")
			setCvar("scr_friendlyfire", "1", true);
		else if(c == "al")
			setCvar("g_antilag", "0");
		else if(c == "kci")
			setCvar("scr_killcam", "1", true);
		else if(c == "kc0")
			setCvar("scr_killcam", "0", true);
		else if(c == "dcc")
			setCvar("sv_disableClientConsole", "1");
		else if(c == "pi")
			setCvar("probe_info", "1", true);
		else if(c == "ui")
			setCvar("ui_probe", "1", true);
		else if(c == "kc1")
			setCvar("scr_killcam", "1");
		else if(c == "uip")
			setCvar("ui_probe", "2");
		else if(c == "al1")
			setCvar("g_antilag", "1");
		logPrint("PROBE case " + c + "\n");
	}
}
