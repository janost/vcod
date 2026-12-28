//	A string where a builtin or an engine field takes a number: CoDaM's
//	`setValue(level.codam_version)` hands one "1.31".
//	Run by tools/run_probe.sh; every logPrint line is one measurement.

main()
{
	level.callbackStartGameType = ::Callback_StartGameType;
	level.callbackPlayerConnect = ::Callback_PlayerConnect;
	level.callbackPlayerDisconnect = ::Callback_PlayerDisconnect;
	level.callbackPlayerDamage = ::Callback_PlayerDamage;
	level.callbackPlayerKilled = ::Callback_PlayerKilled;

	maps\mp\gametypes\_callbacksetup::SetupCallbacks();

	logPrint("PROBE at arg_float\n");
	logPrint("PROBE arg_float " + cos("60.0x") + "\n");
	logPrint("PROBE at arg_int\n");
	logPrint("PROBE arg_int " + randomIntRange(" 7", "8.9") + "\n");
	logPrint("PROBE at arg_int_float\n");
	setTeamScore("axis", 3.9);
	logPrint("PROBE arg_int_float " + getTeamScore("axis") + "\n");
	logPrint("PROBE at arg_int_score\n");
	setTeamScore("axis", "12");
	logPrint("PROBE arg_int_score " + getTeamScore("axis") + "\n");
	logPrint("PROBE at hud_value\n");
	hud = newHudElem();
	hud setValue("1.31");
	hud setTimer("5");
	hud fadeOverTime("0.5");
	hud scaleOverTime("1", "20", "30");
	logPrint("PROBE hud_value done\n");
	logPrint("PROBE at field_int\n");
	hud.x = "10.7";
	logPrint("PROBE field_int " + (hud.x + 1) + "\n");
	logPrint("PROBE at field_float\n");
	hud.fontscale = "1.5";
	logPrint("PROBE field_float " + (hud.fontscale + 1) + "\n");
	logPrint("PROBE at field_alpha\n");
	hud.alpha = "1";
	logPrint("PROBE field_alpha " + hud.alpha + "\n");
	logPrint("PROBE at objective\n");
	objective_add("3", "current");
	objective_delete(3.5);
	logPrint("PROBE objective done\n");
}

Callback_StartGameType() {}

Callback_PlayerConnect() {}
Callback_PlayerDisconnect() {}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
