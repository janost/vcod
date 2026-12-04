// makeCvarServerInfo and the dvar mirror (configstrings 142..237 the names,
// 238..333 the values) against a client's `d` lines (cod2-protocol.md
// 15.4.1.7). An rcon `set probe_case <case>` makes the running script do one
// call within a frame and log it:
//   mz    makeCvarServerInfo("zz_probe_mirror", "5"), a dvar no one made
//   jh    setCvar("jump_height", "40"), a mirrored engine dvar
//   ma    makeCvarServerInfo("aa_probe_mirror", "7"), sorted first
//   pp    setCvar("zz_probe_plain", "1")
//   mp    makeCvarServerInfo("zz_probe_plain", "9"), a dvar that exists
//   mv    setCvar("zz_probe_mirror", "6")
//   ms    setCvar("zz_probe_mirror", "6"), the value unchanged
//   COD2_HOME=<fresh abs path, no +> RCON='<the made by line's>' \
//   CLIENT='<spectate> 127.0.0.1:$PORT --secs <n>' PROBE_UNTIL='PROBE done' \
//   tools/run_probe_cod2_gsc.sh crates/cod2/tests/fixtures/dvars/probe_mirror.gsc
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
		if(c == "mz")
			makeCvarServerInfo("zz_probe_mirror", "5");
		else if(c == "jh")
			setCvar("jump_height", "40");
		else if(c == "ma")
			makeCvarServerInfo("aa_probe_mirror", "7");
		else if(c == "pp")
			setCvar("zz_probe_plain", "1");
		else if(c == "mp")
			makeCvarServerInfo("zz_probe_plain", "9");
		else if(c == "mv")
			setCvar("zz_probe_mirror", "6");
		else if(c == "ms")
			setCvar("zz_probe_mirror", "6");
		logPrint("PROBE case " + c + "\n");
	}
}
