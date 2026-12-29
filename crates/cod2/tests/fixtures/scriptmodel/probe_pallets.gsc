//	The script traces against two brush models that stand off their spawn
//	(cod2-combat.md 9.3): mp_leningrad's *9, a pallet, written over a spawn,
//	*10, the same pallet, above it turned 30 degrees. For a board's face on
//	each of the six sides a line ends short of the face by less than the
//	0.125 a trace keeps, and behind it, and one starts inside the board. Then
//	lines along the top, from a point on it, and down the gap between two
//	boards. Each float logs as
//	its IEEE bits ('-' sets the sign). Run by tools/run_probe_cod2_gsc.sh on
//	mp_leningrad; no client.
//
//	b <pallet> <i> <start> <end> <fraction> <normal> <surface> <entity or -1> <position>	(bulletTrace)
//	p <pallet> <i> <physicsTrace> <bulletTracePassed> <sightTracePassed>

main()
{
	level.callbackStartGameType = ::start;
	level.callbackPlayerConnect = ::nop;
	level.callbackPlayerDisconnect = ::nop;
	level.callbackPlayerDamage = ::nop;
	level.callbackPlayerKilled = ::nop;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

nop(a, b, c, d, e, f, g, h, i, j)
{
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

ask(s, e)
{
	t = bulletTrace(s, e, false, undefined);
	ent = -1;
	if (isDefined(t["entity"]))
		ent = t["entity"] getEntityNumber();
	id = " " + level.name + " " + level.n + " ";
	logPrint("PROBE b" + id + v(s) + " " + v(e) + " " + f(t["fraction"]) + " " + v(t["normal"]) + " " + t["surfacetype"] + " " + ent + " " + v(t["position"]) + "\n");
	logPrint("PROBE p" + id + v(physicsTrace(s, e)) + " " + bulletTracePassed(s, e, false, undefined) + " " + sightTracePassed(s, e, false, undefined) + "\n");
	level.n++;
	return t;
}

//	`pallet`, whose middle is `mid` in its own frame, over `at`.
place(pallet, mid, at, yaw)
{
	pallet.angles = (0, yaw, 0);
	pallet.origin = at - turned(mid, yaw);
}

turned(p, yaw)
{
	x = anglesToForward((0, yaw, 0));
	y = anglesToRight((0, yaw, 0));
	return maps\mp\_utility::vectorScale(x, p[0]) - maps\mp\_utility::vectorScale(y, p[1]) + (0, 0, p[2]);
}

lines(name, at, yaw)
{
	level.name = name;
	level.n = 0;
	dir[0] = (80, 5, 3.25);
	to[0] = (0, 4, 3.5);
	dir[1] = (-80, 3, 3.25);
	to[1] = (0, 4, 3.5);
	dir[2] = (25, 80, 0.5);
	to[2] = (24, 0, 0);
	dir[3] = (23, -80, 0.5);
	to[3] = (24, 0, 0);
	dir[4] = (6, 5, 80);
	to[4] = (6, 4, 3.5);
	dir[5] = (6, -2, -80);
	to[5] = (6, -1, -3.5);
	off[0] = 0.025;
	off[1] = 0.065;
	off[2] = 0.12;
	off[3] = 0.13;
	off[4] = 0.2;
	top = undefined;
	for (i = 0; i < dir.size; i++)
	{
		from = at + turned(dir[i], yaw);
		in = at + turned(to[i], yaw);
		t = ask(from, in);
		n = t["normal"];
		for (k = 0; k < off.size; k++)
			ask(from, t["position"] - maps\mp\_utility::vectorScale(n, off[k]));
		ask(in, from);
		if (i == 4)
			top = t["position"];
		wait 0.05;
	}
	along = turned((60, 0, 0), yaw);
	for (k = 0; k < off.size; k++)
	{
		p = top - (0, 0, off[k]);
		ask(p + along, p - along);
	}
	wait 0.05;
	// The top's own height: an eighth of a unit is exact here.
	on = (top[0], top[1], int((top[2] - 0.125) * 8 + 0.5) * 0.125);
	ask(on, on + (0, 0, 20));
	ask(on + (0, 0, 20), on);
	ask(on, on - (0, 0, 20));
	ask(at + turned((6, 8.5, 30), yaw), at + turned((6, 8.0625, 3.5), yaw));
}

start()
{
	thread run();
}

run()
{
	wait 0.5;
	spawns = getEntArray("mp_tdm_spawn", "classname");
	at = undefined;
	for (i = 0; i < spawns.size && !isDefined(at); i++)
	{
		o = spawns[i].origin;
		if (bulletTrace(o + (0, 0, 16), o + (0, 0, 800), false, undefined)["fraction"] == 1)
			at = (o[0], o[1], int(o[2]) + 300);
	}
	pallets = getEntArray("script_brushmodel", "classname");
	place(pallets[5], (943, 1100, 12), at, 0);
	place(pallets[6], (883, 1099, 12), at + (0, 0, 250), 30);
	wait 0.2;
	lines("still", at, 0);
	lines("turned", at + (0, 0, 250), 30);
	logPrint("PROBE done\n");
}
