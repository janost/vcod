//	What each op leaves behind when it is handed `undefined`, a receiver that
//	is no object, or an operand of a type or value it refuses: the value it
//	has, whether the callee ran and as whom, whether the thread goes on. Each case runs in a thread of its own; at
//	`developer 1` run them one at a time, an error ends the server:
//	  PRE_MAP_ARGS='+set developer 0' tools/run_probe.sh client-probes/probe_undef_ops mp_pavlov
//	  tools/run_probe.sh client-probes/probe_undef_ops mp_pavlov +set probe_first 3 +set probe_last 3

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
	level.me = "level";
	level.self_at_load = "nobody";
	if (isDefined(self))
		level.self_at_load = self.me;
	thread run();
}

run()
{
	level.num = 1;
	level.flt = 1.5;
	// CoD2 and CoD4 fold a pair of constants, and refuse it, at the compile.
	level.none = 0;
	level.fnone = 0.0;
	level.str = "2";
	level.zero = "0";
	level.word = "abc";
	level.fn = ::callee;
	level.arr = [];
	level.arr[0] = 5;
	first = getCvarInt("probe_first");
	last = getCvarInt("probe_last");
	if (last < 1)
	{
		first = 1;
		last = 116;
	}
	// CoD2 and CoD4 end on an error in the load's own frames.
	wait 1;
	for (n = first; n <= last; n++)
	{
		wait 0.1;
		logPrint("PROBE " + n + "\n");
		s = spawnStruct();
		s.me = "caller";
		s thread one(n);
	}
	wait 0.4;
	logPrint("PROBE undef_ops_done\n");
}

show(v)
{
	if (isDefined(v))
		logPrint("PROBE value " + v + "\n");
	else
		logPrint("PROBE value undefined\n");
}

callee(a)
{
	who = "nobody";
	if (isDefined(self))
	{
		who = "somebody";
		if (isDefined(self.me))
			who = self.me;
	}
	logPrint("PROBE ran on " + who + "\n");
	if (isDefined(a))
		logPrint("PROBE argument " + a + "\n");
	return 7;
}

one(n)
{
	switch (n)
	{
	case 1:
		level.unset thread callee(1);
		break;
	case 2:
		level.unset callee(1);
		break;
	case 3:
		x = level.unset callee(1);
		show(x);
		break;
	case 4:
		level.unset [[level.fn]](1);
		break;
	case 5:
		level.unset thread [[level.fn]](1);
		break;
	case 6:
		x = level.num callee(1);
		show(x);
		break;
	case 7:
		level.num thread callee(1);
		break;
	case 8:
		x = level.word callee(1);
		show(x);
		break;
	case 9:
		x = level.arr callee();
		show(x);
		break;
	case 10:
		level.arr thread callee();
		break;
	case 11:
		x = [[level.unset]](1);
		show(x);
		break;
	case 12:
		thread [[level.unset]](1);
		break;
	case 13:
		level.unset [[level.unset]](1);
		break;
	case 14:
		level.unset++;
		show(level.unset);
		break;
	case 15:
		level.flt++;
		show(level.flt);
		break;
	case 16:
		level.str++;
		show(level.str);
		break;
	case 17:
		level.unset--;
		show(level.unset);
		break;
	case 18:
		level.flt--;
		show(level.flt);
		break;
	case 19:
		level.arr[3]++;
		show(level.arr[3]);
		show(level.arr.size);
		break;
	case 20:
		level.nothing.field++;
		break;
	case 21:
		if (level.unset)
			show("then");
		else
			show("else");
		break;
	case 22:
		if (!level.unset)
			show("then");
		else
			show("else");
		break;
	case 23:
		show(!level.unset);
		break;
	case 24:
		show(level.unset && 1);
		break;
	case 25:
		show(level.unset || 0);
		break;
	case 26:
		show(1 && level.unset);
		break;
	case 27:
		show(0 || level.unset);
		break;
	case 28:
		i = 0;
		while (level.unset)
		{
			i++;
			if (i == 3)
				break;
		}
		show(i);
		break;
	case 29:
		show(level.unset.field);
		break;
	case 30:
		level.unset.field = 1;
		show(level.unset);
		break;
	case 31:
		level.unset.field.deeper = 1;
		show(level.unset);
		break;
	case 32:
		level.unset.field[0] = 1;
		show(level.unset);
		break;
	case 33:
		show(level.unset.size);
		break;
	case 34:
		show(level.unset[5]);
		break;
	case 35:
		show(level.arr[level.unset]);
		break;
	case 36:
		level.arr[level.unset] = 1;
		show(level.arr.size);
		break;
	case 37:
		level.arr[level.unset] = undefined;
		show(level.arr.size);
		break;
	case 38:
		level.unset thread callee(level.unset.field);
		break;
	case 39:
		show(level.unset * 2);
		break;
	case 40:
		show((1, level.unset, 2));
		break;
	case 41:
		wait level.unset;
		break;
	case 42:
		level.unset notify("x");
		break;
	case 43:
		level notify(level.unset);
		break;
	case 44:
		level.unset waittill("x");
		break;
	case 45:
		level waittill(level.unset);
		break;
	case 46:
		level.unset endon("x");
		break;
	case 47:
		level endon(level.unset);
		break;
	case 48:
		switch (level.unset)
		{
		case 1:
			show("one");
			break;
		default:
			show("default");
			break;
		}
		break;
	case 49:
		show(0 - level.unset);
		break;
	case 50:
		show(level.unset + 1);
		break;
	case 51:
		show("a" + level.unset);
		break;
	case 52:
		show(level.unset == 1);
		break;
	case 53:
		show(level.unset < 1);
		break;
	case 54:
		show(level.unset % 2);
		break;
	case 55:
		show(level.unset & 2);
		break;
	case 56:
		show(level.word[level.unset]);
		break;
	case 57:
		v = (1, 2, 3);
		show(v[level.unset]);
		break;
	case 58:
		level.unset += 1;
		show(level.unset);
		break;
	case 59:
		if (level.word)
			show("then");
		else
			show("else");
		break;
	case 60:
		show(level.num[5]);
		break;
	case 61:
		show(level.num.field);
		break;
	case 62:
		level.word notify("x");
		break;
	case 63:
		show(level.unset / 0);
		break;
	case 64:
		wait level.word;
		break;
	case 65:
		show(level.self_at_load);
		break;
	case 66:
		b = 1;
		b[0] = 2;
		show(b);
		break;
	case 67:
		show(level.word[7]);
		break;
	case 68:
		v = (1, 2, 3);
		show(v[7]);
		break;
	case 69:
		wait 0 - 1;
		break;
	case 70:
		level.num.field = 1;
		show(level.num);
		break;
	case 71:
		u = level.unset;
		u++;
		show(u);
		break;
	case 72:
		level.flt += level.unset;
		show(level.flt);
		break;
	case 73:
		o = spawn("script_origin", (0, 0, 0));
		o delete();
		wait 0.2;
		o callee(1);
		break;
	case 74:
		o = spawn("script_origin", (0, 0, 0));
		o delete();
		wait 0.2;
		o thread callee(1);
		break;
	case 75:
		if (level.str)
			show("then");
		else
			show("else");
		break;
	case 76:
		if (level.zero)
			show("then");
		else
			show("else");
		break;
	case 77:
		if (!level.str)
			show("then");
		else
			show("else");
		break;
	case 78:
		if (!level.zero)
			show("then");
		else
			show("else");
		break;
	case 79:
		show(!level.str);
		break;
	case 80:
		show(!level.zero);
		break;
	case 81:
		i = 0;
		while (level.zero)
		{
			i++;
			if (i == 3)
				break;
		}
		show(i);
		break;
	case 82:
		show(level.str && 1);
		break;
	case 83:
		show(level.zero || 0);
		break;
	case 84:
		show(1 && level.str);
		break;
	case 85:
		show(0 || level.zero);
		break;
	case 86:
		if (&"MPSCRIPT_AMERICAN")
			show("then");
		else
			show("else");
		break;
	case 87:
		a = [];
		a[0] = 5;
		show(a[0.9]);
		break;
	case 88:
		a = [];
		a[0] = 5;
		a[1.5] = 1;
		show(a.size);
		break;
	case 89:
		a = [];
		a[0] = 5;
		a[0.5] = undefined;
		show(a.size);
		break;
	case 90:
		a = [];
		a[0] = 5;
		a[1.5][0] = 1;
		show(a.size);
		break;
	case 91:
		a = [];
		a[0] = 5;
		a[8388607] = 1;
		show(a[8388607]);
		break;
	case 92:
		a = [];
		a[0] = 5;
		show(a[8388608]);
		break;
	case 93:
		a = [];
		a[0] = 5;
		a[8388608] = 1;
		show(a.size);
		break;
	case 94:
		a = [];
		a[0] = 5;
		a[8388608] = undefined;
		show(a.size);
		break;
	case 95:
		a = [];
		a[0] = 5;
		a[8388608][0] = 1;
		show(a.size);
		break;
	case 96:
		a = [];
		a[0] = 5;
		a[0 - 8257536] = 1;
		show(a[0 - 8257536]);
		break;
	case 97:
		a = [];
		a[0] = 5;
		a[0 - 8257537] = 1;
		show(a[0 - 8257537]);
		break;
	case 98:
		a = [];
		a[0] = 5;
		a[0 - 8257538] = 1;
		show(a[0 - 8257538]);
		break;
	case 99:
		a = [];
		a[0] = 5;
		a[0 - 8257539] = 1;
		show(a[0 - 8257539]);
		break;
	case 100:
		a = [];
		a[0] = 5;
		a[0 - 8290304] = 1;
		show(a[0 - 8290304]);
		break;
	case 101:
		a = [];
		a[0] = 5;
		a[0 - 8290305] = 1;
		show(a[0 - 8290305]);
		break;
	case 102:
		show(level.word[1.5]);
		break;
	case 103:
		v = (1, 2, 3);
		show(v[1.5]);
		break;
	case 104:
		show(level.flt % 2);
		break;
	case 105:
		show(7 % level.flt);
		break;
	case 106:
		show(level.str % 2);
		break;
	case 107:
		show(7 % level.none);
		break;
	case 108:
		show(level.flt / level.none);
		break;
	case 109:
		show(1 / level.fnone);
		break;
	case 110:
		show(level.fnone / level.fnone);
		break;
	case 111:
		show(1 / level.none);
		break;
	case 112:
		r = 1 / level.none;
		show(r % 2);
		break;
	case 113:
		r = level.flt / level.none;
		show(r % 2);
		break;
	case 114:
		r = 7 % level.none;
		show(r % 2);
		break;
	case 115:
		v = (1, 2, 3);
		show(v / level.none);
		break;
	case 116:
		v = (1, 2, 3);
		show(v / (1, level.none, 2));
		break;
	}
	logPrint("PROBE goes on\n");
}

Callback_PlayerConnect() {}
Callback_PlayerDisconnect() {}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
