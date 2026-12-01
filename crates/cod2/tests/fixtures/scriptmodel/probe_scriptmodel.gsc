//	A script model's collision, surface by surface (cod2-combat.md 2.4.2):
//	A Sherman is spawned as a `script_model` 300 over the first tdm spawn point
//	with 600 units of open sky above it, at yaw 0 and then at yaw 90, and
//	each segment of segs(), given in the model's frame, is traced with
//	`bulletTrace` against it and again once it is deleted (the world alone).
//	Each float logs as its IEEE bits ('-' sets the sign). Run by
//	tools/run_probe_cod2_gsc.sh on mp_toujane.
//
//	PROBE smodel <phase> <entity> <origin bits>
//	PROBE strace <phase> <i> <entity or -1> <fraction> <normal> <position>
//	PROBE sdone

main()
{
	level.callbackStartGameType = ::start;
	level.callbackPlayerConnect = ::nop;
	level.callbackPlayerDisconnect = ::nop;
	level.callbackPlayerDamage = ::nop;
	level.callbackPlayerKilled = ::nop;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
	precacheModel(model_name());
}

nop(a, b, c, d, e, f, g, h, i, j)
{
}

model_name()
{
	return "xmodel/vehicle_american_sherman";
}

//	gsc compares floats with a tolerance (1e-8 == 0 holds), so the sign is
//	read off the value scaled by 2^100 and a zero is the doubling that
//	never ends.
f(x)
{
	y = x * 1.0 * 1048576 * 1048576 * 1048576 * 1048576 * 1048576;
	sign = "";
	if (y < 0)
	{
		sign = "-";
		y = 0 - y;
	}
	e = -100;
	while (y >= 16777216)
	{
		y = y * 0.5;
		e++;
	}
	n = 0;
	while (y < 8388608 && n < 400)
	{
		y = y * 2;
		e--;
		n++;
	}
	if (n == 400)
		return "0";
	return sign + ((e + 150) * 8388608 + (int(y) - 8388608));
}

v(p)
{
	return f(p[0]) + " " + f(p[1]) + " " + f(p[2]);
}

//	Start and end in turn, in the model's frame.
segs()
{
	s = [];
	// Two controls straight through the hull, then segments that
	// enter a later surface's bounds past an earlier surface's hit.
	s[s.size] = (0, 0, 160);
	s[s.size] = (0, 0, -40);
	s[s.size] = (200, 0, 40);
	s[s.size] = (-60, 0, 40);
	s[s.size] = (24.734375, 29.15625, 22.34375);
	s[s.size] = (112.953125, 41.328125, 6.125);
	s[s.size] = (-111.25, -33.125, 18.3125);
	s[s.size] = (22.078125, -54.25, 56.578125);
	s[s.size] = (99.390625, -38.890625, 2.109375);
	s[s.size] = (-36.125, -56.046875, 102.015625);
	s[s.size] = (130.453125, -55.1875, 20.890625);
	s[s.size] = (-90.015625, -22.296875, 95.625);
	s[s.size] = (-104.46875, -34.53125, 38.0625);
	s[s.size] = (-10.5625, -44.921875, 79.640625);
	s[s.size] = (58.921875, -4.578125, 122.03125);
	s[s.size] = (-61.8125, -27.96875, 106.40625);
	s[s.size] = (81.171875, 57, 23.390625);
	s[s.size] = (134.5, 42.953125, 85.046875);
	s[s.size] = (133.28125, 50.515625, 8.0625);
	s[s.size] = (44.359375, 38.9375, 3.828125);
	return s;
}

//	`p` in the model's frame to the world, the model at `at` turned `yaw` 0
//	or 90.
world(at, yaw, p)
{
	if (yaw == 90)
		p = (0 - p[1], p[0], p[2]);
	return at + p;
}

traces(phase, at, yaw, s)
{
	for (i = 0; i + 1 < s.size; i += 2)
	{
		tr = bulletTrace(world(at, yaw, s[i]), world(at, yaw, s[i + 1]), false, undefined);
		ent = -1;
		if (isDefined(tr["entity"]))
			ent = tr["entity"] getEntityNumber();
		logPrint("PROBE strace " + phase + " " + i / 2 + " " + ent + " " + f(tr["fraction"]) + " " + v(tr["normal"]) + " " + v(tr["position"]) + "\n");
	}
}

start()
{
	thread run();
}

run()
{
	wait 0.5;
	s = segs();
	spawns = getEntArray("mp_tdm_spawn", "classname");
	at = undefined;
	for (i = 0; i < spawns.size && !isDefined(at); i++)
	{
		o = spawns[i].origin;
		if (bulletTrace(o + (0, 0, 16), o + (0, 0, 600), false, undefined)["fraction"] == 1)
			at = o + (0, 0, 300);
	}
	if (!isDefined(at))
	{
		logPrint("PROBE smodel none\n");
		logPrint("PROBE sdone\n");
		return;
	}
	yaws = [];
	yaws[0] = 0;
	yaws[1] = 90;
	for (k = 0; k < yaws.size; k++)
	{
		model = spawn("script_model", at);
		model setModel(model_name());
		model.angles = (0, yaws[k], 0);
		phase = "yaw" + yaws[k];
		logPrint("PROBE smodel " + phase + " " + model getEntityNumber() + " " + v(model.origin) + "\n");
		wait 0.1;
		traces(phase, at, yaws[k], s);
		model delete();
		wait 0.1;
		traces("world" + yaws[k], at, yaws[k], s);
	}
	logPrint("PROBE sdone\n");
}
