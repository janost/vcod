//	Player clip's server half. Under probe_teleport 1 it puts every axis
//	player on a flat brush floor on mp_carentan and every allied player 200
//	units behind it along -x, both facing +x, once per spawn. Under
//	probe_overlap 1 it then setorigins the axis player onto the allied one 12
//	s and 30 s after both are placed, and logs both players' origins every
//	frame from 1 s before to 3 s after each. Run: PROBE_SECS=200, mp_carentan
//	+set probe_teleport 1. 12 s later the target, --probe-bump-target
//	--probe-team axis --probe-secs 185; 10 s after it the walker, --save-bump
//	--probe-team allies --probe-secs 170.
//
//	The target starts once it sees the walker on its mark: standing 35 s,
//	crouched 25 s, standing 1.5 s (a prone straight out of a crouch is
//	sometimes refused), prone 25 s, standing. The walker runs its script once
//	per stance.
//
//	The other captures and the walker's --capture-tag: overlap (+set
//	probe_overlap 1), overlap-spectator (a plain --probe-secs 185 client
//	joins 3 s before the target and holds slot 0), overlap-wall (+set
//	probe_bump_spot wall as well: the first push drives the walker into a +y
//	wall, the second into its corner with a +x one, cod11-player-clip.md
//	10.4), 15 and uo for the first run on 1.5 and UO, overlap-spectator-15.
//	The PROBE lines and the target's BUMPT stdout lines are the -script.txt
//	files.

main()
{
	thread watch_teleports();
	thread watch_overlap();
	maps\mp\gametypes\dm::main();
}

//	The target's feet. The floor is flat brush from 280 units behind it to 360
//	in front and 70 either side. Under probe_bump_spot wall the walker's spot,
//	200 behind, stands 8.875 short of a +y wall, so StuckInClient's push
//	drives it into the wall (cod11-player-clip.md 10.4).
bump_spot()
{
	if (getcvar("probe_bump_spot") == "wall")
		return (144, 448, 0.25);
	return (1132, -376, -151.875);
}

watch_teleports()
{
	if (getcvar("probe_teleport") != "1")
		return;
	if (getcvar("mapname") != "mp_carentan")
	{
		logPrint("PROBE teleport unsupported " + getcvar("mapname") + "\n");
		return;
	}
	wait 1;
	for (;;)
	{
		players = getentarray("player", "classname");
		for (i = 0; i < players.size; i++)
			players[i] try_place();
		wait 0.05;
	}
}

//	Early returns rather than one compound test: sessionstate is undefined
//	before the first spawn.
try_place()
{
	if (!isdefined(self.sessionstate))
		return;
	if (self.sessionstate != "playing")
	{
		self.probe_placed = undefined;
		return;
	}
	if (isdefined(self.probe_placed))
		return;
	spot = bump_spot();
	if (self.pers["team"] == "allies")
		spot = spot - (200, 0, 0);
	else if (self.pers["team"] != "axis")
		return;
	self.probe_placed = 1;
	self setorigin(spot);
	self setplayerangles((0, 0, 0));
	logPrint("PROBE place " + getTime() + " " + self getEntityNumber() + " " + self.pers["team"] + " " + spot + " 0\n");
}

//	The placed, playing player on `team`, or undefined.
placed_player(team)
{
	players = getentarray("player", "classname");
	for (i = 0; i < players.size; i++)
	{
		p = players[i];
		if (!isdefined(p.probe_placed))
			continue;
		if (!isdefined(p.sessionstate))
			continue;
		if (p.sessionstate != "playing")
			continue;
		if (!isdefined(p.pers["team"]))
			continue;
		if (p.pers["team"] == team)
			return p;
	}
	return undefined;
}

watch_overlap()
{
	if (getcvar("probe_overlap") != "1")
		return;
	for (;;)
	{
		walker = placed_player("allies");
		target = placed_player("axis");
		if (isdefined(walker) && isdefined(target))
			break;
		wait 0.05;
	}
	t0 = getTime();
	logPrint("PROBE both_placed " + t0 + "\n");
	overlap_at(t0, 12000);
	overlap_at(t0, 30000);
	logPrint("PROBE overlap_done " + getTime() + "\n");
}

//	One overlap `at` ms after `t0`, with the per-frame log around it.
overlap_at(t0, at)
{
	while (getTime() < t0 + at - 1000)
		wait 0.05;
	logPrint("PROBE at log_states\n");
	while (getTime() < t0 + at)
	{
		log_states();
		wait 0.05;
	}
	walker = placed_player("allies");
	target = placed_player("axis");
	if (isdefined(walker) && isdefined(target))
	{
		logPrint("PROBE at overlap_setorigin\n");
		spot = walker.origin;
		target setorigin(spot);
		logPrint("PROBE overlap " + getTime() + " " + target getEntityNumber() + " " + walker getEntityNumber() + " " + spot + "\n");
	}
	else
		logPrint("PROBE overlap_missed " + getTime() + "\n");
	while (getTime() < t0 + at + 3000)
	{
		log_states();
		wait 0.05;
	}
}

log_states()
{
	players = getentarray("player", "classname");
	for (i = 0; i < players.size; i++)
	{
		p = players[i];
		if (!isdefined(p.sessionstate))
			continue;
		if (p.sessionstate != "playing")
			continue;
		logPrint("PROBE state " + getTime() + " " + p getEntityNumber() + " " + p.pers["team"] + " " + p.origin + " " + p isonground() + "\n");
	}
}
