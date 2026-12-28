//	Holds a recorder at a spot for tools/retail_shot_diff.sh's demos
//	(crates/common/tests/fixtures/README.md, "shots"). Stock dm with no
//	menus and no connect lines, so nothing covers the view.
//
//	A client named allies or axis plays on that team, standing at
//	`probe_<name>_x`, `_y`, `_z` and facing his `--probe-yaw`, with
//	`probe_<name>_weapon` (m1garand_mp, kar98k_mp). CoD2's probe names every
//	player vcodplay and has no yaw flag: the first is allies, the next axis,
//	each turned to `probe_<name>_yaw`. Any other is a
//	spectator at `probe_x`, `probe_y`, `probe_z`. His view is set to
//	`probe_pitch` (down is positive) and `probe_yaw` every frame, because
//	the probe's own cmds look level.
//
//	PROBE at <name> <origin>

main()
{
	maps\mp\gametypes\dm::main();
	level.callbackStartGameType = ::start;
	level.callbackPlayerConnect = ::connect;
}

//	1.5's and UO's dm precaches the menu serverinfo_<g_gametype>, and a
//	client drops on a menu file it does not have.
start()
{
	gametype = getcvar("g_gametype");
	setcvar("g_gametype", "dm");
	maps\mp\gametypes\dm::Callback_StartGameType();
	setcvar("g_gametype", gametype);
	logPrint("PROBE start done\n");
}

spot(prefix)
{
	return (getcvarfloat(prefix + "x"), getcvarfloat(prefix + "y"), getcvarfloat(prefix + "z"));
}

connect()
{
	self waittill("begin");
	team = self.name;
	if (team == "vcodplay")
	{
		team = "allies";
		if (isdefined(level.probe_player))
			team = "axis";
		level.probe_player = true;
	}
	if (team == "allies" || team == "axis")
	{
		self.pers["team"] = team;
		self.pers["weapon"] = getcvar("probe_" + team + "_weapon");
		if (self.pers["weapon"] == "" && team == "axis")
			self.pers["weapon"] = "kar98k_mp";
		else if (self.pers["weapon"] == "")
			self.pers["weapon"] = "m1garand_mp";
		self maps\mp\gametypes\dm::spawnPlayer();
		self setOrigin(spot("probe_" + team + "_"));
		if (getcvar("probe_" + team + "_yaw") != "")
			self thread hold_view((0, getcvarfloat("probe_" + team + "_yaw"), 0));
	}
	else
	{
		self.pers["team"] = "spectator";
		self.sessionteam = "spectator";
		angles = (getcvarfloat("probe_pitch"), getcvarfloat("probe_yaw"), 0);
		self maps\mp\gametypes\dm::spawnSpectator(spot("probe_"), angles);
		self thread hold_view(angles);
	}
	wait 0.5;
	logPrint("PROBE at " + self.name + " " + self.origin + "\n");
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
