//	What a persisting map_restart and map change do with a g_gametype set
//	from the console while the level runs (cod11-map-cycle.md 5.5.1). Needs
//	no client, but differs per build, so it is no retail-captures.txt section.
//	Load 1 waits 10 s for an rcon `g_gametype dm`, then map_restart(true);
//	load 2 waits 3 s and calls map_restart(false). 1.5b and UO drop the
//	pending dm at the first restart, so load 3 runs this script again; 1.1d
//	keeps it latched and escalates the second restart to a spawn of dm, so
//	no load 3 line is logged. Load 3 waits 10 s for a second `g_gametype dm`,
//	then exitLevel(true) onto the rotation's other map; load 4 logs whether
//	that spawn kept this gametype.
//	  PRE_MAP_ARGS='+set rconpassword probe +set sv_mapRotation "map mp_harbor"' \
//	    SECS=40 tools/run_probe.sh client-probes/probe_restartgt mp_pavlov
//	with `rcon probe g_gametype dm` sent after `PROBE load 1` and after
//	`PROBE load 3`, and `rcon probe g_gametype` after each load.

main()
{
	level.callbackStartGameType = ::Callback_StartGameType;
	level.callbackPlayerConnect = ::Callback_PlayerConnect;
	level.callbackPlayerDisconnect = ::Callback_PlayerDisconnect;
	level.callbackPlayerDamage = ::Callback_PlayerDamage;
	level.callbackPlayerKilled = ::Callback_PlayerKilled;

	maps\mp\gametypes\_callbacksetup::SetupCallbacks();

	// A cvar counts the loads: game[] is what the second restart drops.
	n = getCvarInt("probe_restartgt_load") + 1;
	setCvar("probe_restartgt_load", n);
	logPrint("PROBE load " + n + " g_gametype " + getCvar("g_gametype") + " game " + isdefined(game["kept"]) + "\n");
	game["kept"] = 1;
	if (n == 1)
		thread restart_after(10, true);
	else if (n == 2)
		thread restart_after(3, false);
	else if (n == 3)
		thread exit_after(10);
	else
		logPrint("PROBE done\n");
}

exit_after(secs)
{
	wait secs;
	logPrint("PROBE exit 1\n");
	exitLevel(true);
}

restart_after(secs, persist)
{
	wait secs;
	logPrint("PROBE restart " + persist + "\n");
	map_restart(persist);
}

Callback_StartGameType() {}

Callback_PlayerConnect() {}
Callback_PlayerDisconnect() {}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
