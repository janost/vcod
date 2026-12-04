// A game script writing a configstring (setTeamScore: allies is
// configstring 6) against a client's `d` lines (cod2-protocol.md 15.4.1.8).
// An rcon `set probe_case <case>` makes the running script do its calls
// within one frame and log it:
//   a    setTeamScore("allies", 3)
//   b    setTeamScore("allies", 3), the value unchanged
//   c    setTeamScore("allies", 4)
//   r    setTeamScore("allies", 5), 6, then 5
//   s    setTeamScore("allies", 7), then 7 again
//   t    setTeamScore("allies", 7), the value unchanged
//   COD2_HOME=<fresh abs path, no +> RCON='<the made by line's>' \
//   CLIENT='<spectate> 127.0.0.1:$PORT --secs <n>' PROBE_UNTIL='PROBE done' \
//   tools/run_probe_cod2_gsc.sh crates/cod2/tests/fixtures/dvars/probe_script_cs.gsc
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
		if(c == "a" || c == "b")
			setTeamScore("allies", 3);
		else if(c == "c")
			setTeamScore("allies", 4);
		else if(c == "r")
		{
			setTeamScore("allies", 5);
			setTeamScore("allies", 6);
			setTeamScore("allies", 5);
		}
		else if(c == "s")
		{
			setTeamScore("allies", 7);
			setTeamScore("allies", 7);
		}
		else if(c == "t")
			setTeamScore("allies", 7);
		logPrint("PROBE case " + c + "\n");
	}
}
