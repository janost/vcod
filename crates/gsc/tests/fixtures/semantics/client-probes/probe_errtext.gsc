//	What the console says of a runtime error: the text, where it points and
//	who called (cod11-gsc-language.md 9.1.1). An error ends the server at
//	`developer 1`, so `probe_case` picks one a run:
//	  PROBE_CONSOLE=out.txt tools/run_probe.sh client-probes/probe_errtext mp_pavlov +set probe_case 1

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
	if (getCvarInt("probe_case") == 31)
		inner(1, 0);
	thread run();
}

run()
{
	wait 0.2;
	n = getCvarInt("probe_case");
	logPrint("PROBE case " + n + "\n");
	b = 1;
	switch (n)
	{
	case 1:
		outer(0);
		break;
	case 2:
		if (level.unset)
			x = 1;
		break;
	case 3:
		thread inner(1, 0);
		break;
	case 4:
		thread later();
		break;
	case 5:
		a = 1 +
			inner(1,
				1) + level.unset;
		break;
	case 6:
		c = b + 1; d = "a" + level.unset; e = 1;
		break;
	case 7:
		f = level.unset.field;
		break;
	case 8:
		level.unset.field = 1;
		break;
	case 9:
		g = "abc"[7];
		break;
	case 10:
		[[level.unset]]();
		break;
	case 11:
		level.unset thread inner(1, 1);
		break;
	case 12:
		if ("a")
			x = 2;
		break;
	case 13:
		h = distance(level.unset, (0, 0, 0));
		break;
	case 14:
		level setOrigin((0, 0, 0));
		break;
	case 15:
		if (b == 1 && b < "x")
			x = 2;
		break;
	case 16:
		if (b && level.unset)
			x = 2;
		break;
	case 17:
		if (level.unset || b)
			x = 2;
		break;
	case 18:
		x = !level.unset;
		break;
	case 19:
		x = (int)level.unset;
		break;
	case 20:
		wait level.unset;
		break;
	case 21:
		x = (1, level.unset, 2);
		break;
	case 22:
		x = b[0];
		break;
	case 23:
		b[0] = 1;
		break;
	case 24:
		level.unset notify("x");
		break;
	case 25:
		level notify(level.unset);
		break;
	case 26:
		level.unset waittill("x");
		break;
	case 27:
		x = level.unset[0];
		break;
	case 28:
		waits();
		break;
	case 29:
		waited();
		x = b / 0;
		break;
	case 30:
		thread told();
		wait 0.1;
		level notify("told");
		break;
	case 32:
		b += level.unset;
		break;
	case 33:
		switch (level.unset)
		{
		case 1:
			break;
		}
		break;
	case 34:
		while (b < 3 + 4 && level.unset)
			b++;
		break;
	case 35:
		for (i = 0; i < "x"; i++)
			b++;
		break;
	case 36:
		forever();
		break;
	case 37:
		level.unset endon("x");
		break;
	case 38:
		x = later2().field;
		break;
	case 39:
		b = [];
		x = b[level.unset];
		break;
	case 40:
		b = [];
		b[level.unset] = 1;
		break;
	case 41:
		x = randomInt("a", "b" + level.unset);
		break;
	case 42:
		level.unset++;
		break;
	case 43:
		x = "a" + (b == 1) + (level.unset < 3);
		break;
	case 44:
		x = [[b]](1);
		break;
	case 45:
		level.unset later2();
		break;
	case 46:
		wait 0 - 1;
		break; case 47: thread matched(); level notify("m", 1); break;
	}
	logPrint("PROBE errtext_done\n");
}

waits()
{
	wait 0.1;
	inner(1, 0);
}

waited()
{
	wait 0.1;
}

told()
{
	level waittill("told");
	inner(1, 0);
}

forever()
{
	forever();
}

later2()
{
}

outer(n)
{
	x = 1;
	y = middle(x, n);	return y;
}

middle(a, b)
{
	return [[::inner]](a, b);
}

inner(a, b)
{
	return a / b;
}

later()
{
	wait 0.2;
	inner(2, 0);
}

Callback_PlayerConnect() {}
Callback_PlayerDisconnect() {}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}

matched()
{
	level waittillmatch("m", level.unset);
}
