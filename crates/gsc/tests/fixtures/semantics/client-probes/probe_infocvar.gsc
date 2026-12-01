//	What `setCvar`'s third argument does on 1.5 and UO: the cvar registers
//	with 0x3000 instead of 0x1000, and 0x2000 rides the serverinfo string as
//	CVAR_SERVERINFO does until the next load clears it (cod11-map-cycle.md
//	5.5.2, "The 0x2000 flag"). Load 1 sets probe_si_flag with the argument
//	true, probe_si_plain without it, and probe_si_false with false; load 2
//	sets nothing. The measurement is the getstatus serverinfo and rcon
//	`cvarlist probe_si`, polled while it runs:
//	  PRE_MAP_ARGS='+set rconPassword probe +set probe_infocvar_persist 0' \
//	    SECS=14 PROBE_UNTIL='PROBE done' \
//	    tools/run_probe.sh client-probes/probe_infocvar mp_pavlov &
//	  tools/oob_poll.py 28970 12 getstatus 'rcon probe cvarlist probe_si'
//	(COD_VERSION=uo: mp_cassino). Each load logs its counter and the
//	PROBE lines below; probe_infocvar_persist 1 restarts with map_restart(true).

main()
{
	level.callbackStartGameType = ::Callback_StartGameType;
	level.callbackPlayerConnect = ::Callback_PlayerConnect;
	level.callbackPlayerDisconnect = ::Callback_PlayerDisconnect;
	level.callbackPlayerDamage = ::Callback_PlayerDamage;
	level.callbackPlayerKilled = ::Callback_PlayerKilled;

	maps\mp\gametypes\_callbacksetup::SetupCallbacks();

	n = getCvarInt("probe_infocvar_load") + 1;
	setCvar("probe_infocvar_load", n);
	logPrint("PROBE load " + n + "\n");
	if (n == 1)
	{
		setCvar("probe_si_flag", "on", true);
		setCvar("probe_si_plain", "on");
		setCvar("probe_si_false", "on", false);
		thread restart();
	}
	else
		thread finish();
}

restart()
{
	wait 4;
	logPrint("PROBE restart\n");
	map_restart(getCvarInt("probe_infocvar_persist"));
}

finish()
{
	wait 4;
	logPrint("PROBE done\n");
}

Callback_StartGameType() {}

Callback_PlayerConnect() {}
Callback_PlayerDisconnect() {}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
