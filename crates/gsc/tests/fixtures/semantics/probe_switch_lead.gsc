//	Statements before the first label of a `switch`: the CoD1 games compile
//	them and never run them, as a released zombie mod does with a whole nested
//	`switch`. CoD2 and CoD4 refuse the file. Run by tools/run_probe.sh.

main()
{
	level.callbackStartGameType = ::Callback_StartGameType;
	level.callbackPlayerConnect = ::Callback_PlayerConnect;
	level.callbackPlayerDisconnect = ::Callback_PlayerDisconnect;
	level.callbackPlayerDamage = ::Callback_PlayerDamage;
	level.callbackPlayerKilled = ::Callback_PlayerKilled;

	maps\mp\gametypes\_callbacksetup::SetupCallbacks();

	x = 1;
	switch (x)
	{
		set = 1;
		logPrint("PROBE lead ran\n");
	case 1:
		logPrint("PROBE matched " + isDefined(set) + "\n");
		break;
	}

	switch (x)
	{
		break;
	default:
		logPrint("PROBE default\n");
	}

	switch (1 == x)
	{
		switch (x)
		{
		case 1:
			logPrint("PROBE nested ran\n");
			break;
		}
	}
	logPrint("PROBE after\n");
}

Callback_StartGameType() {}

Callback_PlayerConnect() {}
Callback_PlayerDisconnect() {}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
