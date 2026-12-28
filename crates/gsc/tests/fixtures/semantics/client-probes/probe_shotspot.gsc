//	Holds a recorder at a spot for tools/retail_shot_diff.sh's demos
//	(crates/common/tests/fixtures/README.md, "shots"). Stock dm with no
//	menus and no connect lines, so nothing covers the view.
//
//	A client named allies or axis plays on that team, standing at
//	`probe_<name>_x`, `_y`, `_z` and facing his `--probe-yaw`, with
//	`probe_<name>_weapon` (m1garand_mp, kar98k_mp). Any other is a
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
}

spot(prefix)
{
	return (getcvarfloat(prefix + "x"), getcvarfloat(prefix + "y"), getcvarfloat(prefix + "z"));
}

connect()
{
	self waittill("begin");
	if (self.name == "allies" || self.name == "axis")
	{
		self.pers["team"] = self.name;
		self.pers["weapon"] = getcvar("probe_" + self.name + "_weapon");
		if (self.pers["weapon"] == "" && self.name == "axis")
			self.pers["weapon"] = "kar98k_mp";
		else if (self.pers["weapon"] == "")
			self.pers["weapon"] = "m1garand_mp";
		self maps\mp\gametypes\dm::spawnPlayer();
		self setOrigin(spot("probe_" + self.name + "_"));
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
