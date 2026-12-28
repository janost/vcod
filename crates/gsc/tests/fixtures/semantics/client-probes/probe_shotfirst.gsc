//	Holds a playing client at a spot for the first-person demos of
//	tools/retail_shot_diff.sh (crates/common/tests/fixtures/README.md,
//	"shots/fp"). Stock dm with no menus. The first client is the recorder: allies,
//	`probe_weapon`, at `probe_x`, `probe_y`, `probe_z`, his view turned once to
//	`probe_pitch` and `probe_yaw`, with `probe_health`. The second is axis at
//	`probe_axis_x`, `_y`, `_z`.
//
//	With `probe_fx` 1 it runs a scene `probe_fx_wait` s after his spawn: at 1 s
//	`probe_fx_a` at `probe_fx_x`, `_y`, `_z`; 4 s `probe_fx_b` there; 6 s the
//	second player dies.
//
//	PROBE at <name> <origin>; PROBE scene <time>

main()
{
	maps\mp\gametypes\dm::main();
	level.callbackStartGameType = ::start;
	level.callbackPlayerConnect = ::connect;
	if (getcvar("probe_fx_a") != "")
		level.probe_a = loadfx(getcvar("probe_fx_a"));
	if (getcvar("probe_fx_b") != "")
		level.probe_b = loadfx(getcvar("probe_fx_b"));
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
	if (!isdefined(level.probe_first))
	{
		level.probe_first = self;
		self.pers["team"] = "allies";
		self.pers["weapon"] = getcvar("probe_weapon");
		self maps\mp\gametypes\dm::spawnPlayer();
		self setOrigin(spot("probe_"));
		self setPlayerAngles((getcvarfloat("probe_pitch"), getcvarfloat("probe_yaw"), 0));
		if (getcvarint("probe_health") > 0)
			self.health = getcvarint("probe_health");
	}
	else
	{
		level.probe_second = self;
		self.pers["team"] = "axis";
		self.pers["weapon"] = "kar98k_mp";
		self maps\mp\gametypes\dm::spawnPlayer();
		self setOrigin(spot("probe_axis_"));
	}
	wait 0.5;
	logPrint("PROBE at " + self.name + " " + self.origin + "\n");
	if (self == level.probe_first && getcvarint("probe_fx") == 1)
		self thread scene();
}

scene()
{
	wait getcvarfloat("probe_fx_wait");
	logPrint("PROBE scene " + gettime() + "\n");
	wait 1;
	if (isdefined(level.probe_a))
		playfx(level.probe_a, spot("probe_fx_"));
	wait 3;
	if (isdefined(level.probe_b))
		playfx(level.probe_b, spot("probe_fx_"));
	wait 2;
	if (isdefined(level.probe_second))
		level.probe_second suicide();
}
