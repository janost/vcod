//	`probe_undef_ops` for the CoD1 games' casts and builtins: a cast that
//	fails, an argument or a receiver a builtin does not take.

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
	level.num = 1;
	level.word = "abc";
	level.arr = [];
	level.arr[0] = 5;
	first = getCvarInt("probe_first");
	last = getCvarInt("probe_last");
	if (last < 1)
	{
		first = 1;
		last = 19;
	}
	wait 1;
	for (n = first; n <= last; n++)
	{
		wait 0.1;
		logPrint("PROBE " + n + "\n");
		thread one(n);
	}
	wait 0.2;
	logPrint("PROBE undef_args_done\n");
}

show(v)
{
	if (isDefined(v))
		logPrint("PROBE value " + v + "\n");
	else
		logPrint("PROBE value undefined\n");
}

one(n)
{
	switch (n)
	{
	case 1:
		x = (int)level.unset;
		show(x);
		break;
	case 2:
		x = (float)level.unset;
		show(x);
		break;
	case 3:
		x = (int)level.word;
		show(x);
		break;
	case 4:
		x = (int)level.arr;
		show(x);
		break;
	case 5:
		show(distance(level.unset, (3, 4, 0)));
		break;
	case 6:
		show(distance((3, 4, 0)));
		break;
	case 7:
		show(randomInt("a"));
		break;
	case 8:
		show(getCvarInt(level.unset));
		break;
	case 9:
		level setOrigin((0, 0, 0));
		break;
	case 10:
		level.unset setOrigin((0, 0, 0));
		break;
	case 11:
		show(level getEntityNumber());
		break;
	case 12:
		setCvar("probe_set", level.unset);
		show(getCvar("probe_set"));
		break;
	case 13:
		o = spawn(level.unset, (0, 0, 0));
		show(isDefined(o));
		break;
	case 14:
		logPrint(level.unset);
		break;
	case 15:
		o = getEntArray(level.unset, "classname");
		show(o.size);
		break;
	case 16:
		o = spawn("script_origin", (1, 2, 3));
		o setOrigin(level.unset);
		show(o.origin);
		break;
	case 17:
		o = spawn("script_origin", (1, 2, 3));
		o.origin = level.unset;
		show(o.origin);
		break;
	case 18:
		show(vectorToAngles(level.num));
		break;
	case 19:
		o = spawn("script_origin", (1, 2, 3));
		o setModel(level.unset);
		break;
	}
	logPrint("PROBE goes on\n");
}

Callback_PlayerConnect() {}
Callback_PlayerDisconnect() {}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
