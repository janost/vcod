//	Holds a recorder at a spot for tools/retail_shot_diff.sh's CoD4 demos
//	(crates/cod4/tests/fixtures/README.md, "shots"). A bare gametype: no
//	menus, no timers, no HUD of its own, so nothing covers the view.
//
//	With `probe_allies_x` set the first client is a marine at
//	`probe_allies_x`, `_y`, `_z` facing `probe_allies_yaw`, with
//	`probe_axis_x` the next an opfor soldier. Every other client is a
//	spectator with his eye at `probe_x`, `probe_y`, `probe_z`. All views are
//	set every frame, because the probe's own cmds look level.
//
//	PROBE at <origin>

main()
{
	level.callbackStartGameType = ::start;
	level.callbackPlayerConnect = ::connect;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::damage;
	level.callbackPlayerKilled = ::damage;
	level.callbackPlayerLastStand = ::damage;
}

nothing()
{
}

damage(a, b, c, d, e, f, g, h, i, j)
{
}

start()
{
	level.probe_teams = [];
	if (getDvar("probe_allies_x") != "")
	{
		mptype\mptype_ally_cqb::precache();
		precacheItem("m16_mp");
		level.probe_teams[level.probe_teams.size] = "allies";
	}
	if (getDvar("probe_axis_x") != "")
	{
		mptype\mptype_axis_cqb::precache();
		precacheItem("ak47_mp");
		level.probe_teams[level.probe_teams.size] = "axis";
	}
	level.probe_next = 0;
	logPrint("PROBE start done\n");
}

spot(prefix)
{
	return (getDvarFloat(prefix + "x"), getDvarFloat(prefix + "y"), getDvarFloat(prefix + "z"));
}

connect()
{
	self waittill("begin");
	self.archivetime = 0;
	self.psoffsettime = 0;
	self.spectatorclient = -1;
	if (level.probe_next < level.probe_teams.size)
	{
		team = level.probe_teams[level.probe_next];
		level.probe_next++;
		self.team = team;
		self.sessionteam = team;
		self.sessionstate = "playing";
		self.maxhealth = 100;
		self.health = 100;
		angles = (0, getDvarFloat("probe_" + team + "_yaw"), 0);
		self spawn(spot("probe_" + team + "_"), angles);
		weapon = "m16_mp";
		if (team == "axis")
		{
			weapon = "ak47_mp";
			self mptype\mptype_axis_cqb::main();
		}
		else
			self mptype\mptype_ally_cqb::main();
		self giveWeapon(weapon);
		self setSpawnWeapon(weapon);
		self switchToWeapon(weapon);
	}
	else
	{
		self.team = "spectator";
		self.sessionteam = "spectator";
		self.sessionstate = "spectator";
		angles = (getDvarFloat("probe_pitch"), getDvarFloat("probe_yaw"), 0);
		self spawn(spot("probe_"), angles);
	}
	self thread hold_view(angles);
	wait 0.5;
	logPrint("PROBE at " + self.origin + "\n");
}

hold_view(angles)
{
	self endon("disconnect");
	for (;;)
	{
		self setPlayerAngles(angles);
		wait 0.05;
	}
}
