//	Ladder captures' server half. Under probe_teleport 1 it puts every allied
//	player at the foot of mp_ship's hold ladder (4332 -94 57), facing the
//	rungs at yaw 90, or at probe_spot's, once per spawn. Run: PROBE_SECS=60,
//	mp_ship +set probe_teleport 1. 8 s later --probe-team allies
//	--probe-ladder 90 --probe-secs 45, which prints a LADDER line per change
//	(cod11-combat.md 9.7).
//
//	--save-ladder <script> --probe-secs 60 runs a climb script instead and
//	writes playerstate/mp_ship-dm-ladder[-<tag>].txt, whose header lists the
//	phases: `full`, `climb` (straight up), `turn` (sweeps the view past the
//	yaw cap, as a mouse does) and `grab` (from the first live snapshot: turns
//	180 in place and walks into the rungs).
//
//	Another ladder: +set probe_spot 1 with probe_spot_x, _y, _z and _yaw, and
//	the same yaw in --probe-ladder. The crow's nest is 4959 64 693 at 0
//	(--capture-tag crowsnest-climb --probe-secs 35), the second grab 4308 -94
//	57 at 240 (grab-11). On 1.5 and UO the tags are 1.5, uo, turn-1.5,
//	turn-uo, grab-15 and grab-uo.

main()
{
	thread watch_teleports();
	maps\mp\gametypes\dm::main();
}

watch_teleports()
{
	if (getcvar("probe_teleport") != "1")
		return;
	if (getcvar("mapname") != "mp_ship")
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
	if (self.pers["team"] != "allies")
		return;
	self.probe_placed = 1;
	spot = (4332, -94, 57);
	yaw = 90;
	//	probe_spot 1 puts the player at another ladder's foot, at
	//	probe_spot_x/y/z facing probe_spot_yaw.
	if (getcvar("probe_spot") == "1")
	{
		spot = (getcvarfloat("probe_spot_x"), getcvarfloat("probe_spot_y"), getcvarfloat("probe_spot_z"));
		yaw = getcvarfloat("probe_spot_yaw");
	}
	self setorigin(spot);
	self setplayerangles((0, yaw, 0));
	logPrint("PROBE place " + getTime() + " " + self getEntityNumber() + " " + spot + "\n");
}
