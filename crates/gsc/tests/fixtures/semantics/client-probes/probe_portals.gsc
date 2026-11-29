//	Area portals on mp_carentan under stock dm: the stock blocks of *4, *6,
//	*8 and *9 replaced by
//	crates/server/tests/fixtures/portals/mp_carentan-portals.ent and every
//	open leaf under node 616's front child (x 1024..2048, y past 2048) moved
//	to area 1 (the fixture header has the recipe; docs/research/cod11-movers.md
//	26.11):
//
//	door_p  *6  a func_door over node 616's plane, wait 1
//	door_q  *4  a func_door over the same plane, wait 3
//	m1      *9  a func_door that never moves, in area 1
//	m0      *8  a func_door that never moves, in area 0
//
//	One `--probe-uo-weapon direct` axis client, holding no keys, stands in
//	area 0 while door_p opens and shuts, then while both doors open and
//	door_p shuts first, then in area 1 while door_q opens and shuts, then
//	while door_p is used again 200 ms into its opening and turns back.
//	What the client is sent of m0 and m1 is the measurement; the log has
//	the doors' origins each frame from 1000:
//
//	PROBE f <time> <door_p> <door_q> <player>
//	PROBE spot <name> <origin>
//	PROBE phase <name> <time>
//	PROBE done

main()
{
	thread run();
	maps\mp\gametypes\dm::main();
}

ground_at(p, name)
{
	tr = bullettrace(p, p + (0, 0, -512), false, undefined);
	at = tr["position"];
	logPrint("PROBE spot " + name + " " + at + "\n");
	return at;
}

ent(name)
{
	return getent(name, "targetname");
}

log_frames()
{
	p = ent("door_p");
	q = ent("door_q");
	for (;;)
	{
		o = "none";
		if (isdefined(level.probe_placed))
			o = level.probe_player.origin;
		logPrint("PROBE f " + gettime() + " " + p.origin + " " + q.origin + " " + o + "\n");
		wait 0.05;
	}
}

place(p)
{
	level.probe_placed = true;
	level.probe_player setorigin(p);
	level.probe_player setplayerangles((0, 90, 0));
}

use(name)
{
	ent(name) useBy(level.probe_player);
}

run()
{
	if (getcvar("mapname") != "mp_carentan")
	{
		logPrint("PROBE unsupported " + getcvar("mapname") + "\n");
		return;
	}
	wait 1;
	thread log_frames();
	spot_0 = ground_at((1100, 1700, 100), "0");
	spot_1 = ground_at((1100, 2400, 100), "1");
	for (;;)
	{
		pl = getentarray("player", "classname");
		if (pl.size > 0 && pl[0].sessionstate == "playing")
			break;
		wait 0.05;
	}
	level.probe_player = pl[0];
	level.probe_player iprintln("PROBE_IN 0 0 0");
	wait 0.5;

	logPrint("PROBE phase closed " + gettime() + "\n");
	place(spot_0);
	wait 1;

	logPrint("PROBE phase open " + gettime() + "\n");
	use("door_p");
	wait 3;

	logPrint("PROBE phase two " + gettime() + "\n");
	use("door_p");
	wait 0.5;
	use("door_q");
	wait 5;

	logPrint("PROBE phase far " + gettime() + "\n");
	place(spot_1);
	wait 1;
	use("door_q");
	wait 5;

	logPrint("PROBE phase reverse " + gettime() + "\n");
	use("door_p");
	wait 0.2;
	use("door_p");
	wait 2;
	logPrint("PROBE done\n");
}
