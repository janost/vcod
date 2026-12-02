//	What a restart does with a g_gametype the level's own script set
//	(cod11-map-cycle.md 5.5.2). Needs no client, but differs per build, so it
//	is no retail-captures.txt section. `probe_scriptgt_mode` picks the run:
//	  nopersist  setCvar("g_gametype", "dm"), then map_restart(false)
//	  persist    setCvar("g_gametype", "dm"), then map_restart(true)
//	  case       setCvar("g_gametype", "PROBE_SCRIPTGT"), then map_restart(false)
//	  missing    setCvar("g_gametype", "probe_nosuch"), then map_restart(true)
//	  samestep   missing's pair in one thread step, no wait between them
//	Each load logs the counter, g_gametype and sv_serverid (a restart moves
//	its low nibble, a spawn its high one). A load of dm logs nothing; the
//	console's "g_gametype variable change -- restarting." and games_mp.log's
//	InitGame line tell a spawn of dm from a restart into it.
//	  PROBE_CONSOLE=tmp/console.txt PRE_MAP_ARGS='+set probe_scriptgt_mode nopersist' \
//	    SECS=10 tools/run_probe.sh client-probes/probe_scriptgt mp_pavlov
//	(COD_VERSION=uo: mp_cassino); games_mp.log is under the homepath it prints.

main()
{
	level.callbackStartGameType = ::Callback_StartGameType;
	level.callbackPlayerConnect = ::Callback_PlayerConnect;
	level.callbackPlayerDisconnect = ::Callback_PlayerDisconnect;
	level.callbackPlayerDamage = ::Callback_PlayerDamage;
	level.callbackPlayerKilled = ::Callback_PlayerKilled;

	maps\mp\gametypes\_callbacksetup::SetupCallbacks();

	n = getCvarInt("probe_scriptgt_load") + 1;
	setCvar("probe_scriptgt_load", n);
	mode = getCvar("probe_scriptgt_mode");
	logPrint("PROBE load " + n + " mode " + mode + " g_gametype " + getCvar("g_gametype") + " sv_serverid " + getCvar("sv_serverid") + " game " + isdefined(game["kept"]) + "\n");
	game["kept"] = 1;
	if (n == 1)
		thread set_and_restart(mode);
	else
		logPrint("PROBE done\n");
}

set_and_restart(mode)
{
	wait 1;
	if (mode == "case")
		value = "PROBE_SCRIPTGT";
	else if (mode == "missing")
		value = "probe_nosuch";
	else
		value = "dm";
	persist = mode == "persist" || mode == "missing" || mode == "samestep";
	if (mode == "samestep")
	{
		setCvar("g_gametype", "probe_nosuch");
		logPrint("PROBE restart " + persist + "\n");
		map_restart(persist);
		return;
	}
	setCvar("g_gametype", value);
	logPrint("PROBE set g_gametype " + getCvar("g_gametype") + "\n");
	wait 1;
	logPrint("PROBE restart " + persist + "\n");
	map_restart(persist);
}

Callback_StartGameType() {}

Callback_PlayerConnect() {}
Callback_PlayerDisconnect() {}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
