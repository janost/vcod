// A latched sv_maxclients against the clients it would cut off
// (cod2-protocol.md 15.4.1.3): half a second into the first load the probe
// calls addTestClient twelve times (retail's eleven clients are bot1 to
// bot11, slots 0 to 10), and each load logs the gametype it runs and the two
// dvars a second in. `probe_setgt` on the command line
// makes the first load set g_gametype from the script once the clients are
// in. RCON then latches dvars and restarts. An rcon `set probe_max <n>`
// makes the running script `setCvar("sv_maxclients", <n>)` within a frame
// and log it (15.4.1.4).
//   COD2_HOME=<fresh abs path, no +> SRV='<the made by line's>' RCON='<its>' \
//   PROBE_UNTIL='PROBE done' tools/run_probe_cod2_gsc.sh \
//   crates/cod2/tests/fixtures/dvars/probe_slots.gsc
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
	thread report();
	thread watch();
	if(getCvar("probe_bots") != "")
		return;
	setCvar("probe_bots", "1");
	thread addBots();
}

addBots()
{
	wait 0.5;
	for(i = 0; i < 12; i++)
	{
		addTestClient();
		wait 0.05;
	}
	if(getCvar("probe_setgt") != "")
		setCvar("g_gametype", getCvar("probe_setgt"));
	wait 1;
	logPrint("PROBE done\n");
}

report()
{
	wait 1;
	logPrint("PROBE load probe_slots " + getCvar("g_gametype") + " " + getCvar("sv_maxclients") + "\n");
}

watch()
{
	for(;;)
	{
		wait 0.05;
		n = getCvar("probe_max");
		if(n == "")
			continue;
		setCvar("probe_max", "");
		setCvar("sv_maxclients", n);
		logPrint("PROBE set sv_maxclients " + n + " " + getCvar("sv_maxclients") + "\n");
	}
}
