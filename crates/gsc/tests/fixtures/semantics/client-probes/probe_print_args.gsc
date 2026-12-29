//	What a print makes of an argument that is no text (cod11-gsc-language.md 9.7). An error ends the
//	server at `developer 1`, so `probe_case` picks one a run:
//	  PROBE_UNTIL='PROBE done' tools/run_probe.sh client-probes/probe_print_args mp_pavlov +set probe_case 1

main()
{
	level.callbackStartGameType = ::Callback_StartGameType;
	level.callbackPlayerConnect = ::Callback_PlayerConnect;
	level.callbackPlayerDisconnect = ::Callback_PlayerDisconnect;
	level.callbackPlayerDamage = ::Callback_PlayerDamage;
	level.callbackPlayerKilled = ::Callback_PlayerKilled;

	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

Callback_StartGameType()
{
	thread run();
}

run()
{
	wait 0.2;
	n = getCvarInt("probe_case");
	logPrint("PROBE case " + n + "\n");
	switch (n)
	{
	case 1:
		iPrintLn(&"PROBE_KEY", level.unset);
		break;
	case 2:
		iPrintLn(&"PROBE_KEY", []);
		break;
	case 3:
		iPrintLn(&"PROBE_KEY", level);
		break;
	case 4:
		iPrintLn(&"PROBE_KEY", ::main);
		break;
	case 5:
		iPrintLn(&"PROBE_KEY", spawn("script_origin", (0, 0, 0)));
		break;
	case 6:
		iPrintLn(&"PROBE_KEY", newHudElem());
		break;
	case 7:
		iPrintLn();
		break;
	case 8:
		announcement(&"PROBE_KEY", level.unset);
		break;
	}
	logPrint("PROBE done\n");
}

Callback_PlayerConnect() {}
Callback_PlayerDisconnect() {}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
