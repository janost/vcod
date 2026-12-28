//	Whom `ps.stats[3]` and `stats[4]` name (docs/protocol-1.1.md, "Whom `stats[3]` names").
//	Stock tdm on mp_carentan, any patch.
//
//	Two `--probe-uo-weapon direct` clients, allies then axis, and a
//	`--probe-follow` spectator. The allied player, the viewer, stands on
//	probe_leanhit's site, the axis one 256 units in front of him facing back;
//	both views are set every frame. Each phase changes one thing and holds it
//	for a second:
//
//	PROBE phase <time> <name>
//
//	`barrel` puts a barrel's script_model between them. `dead`, `spectator`
//	and `body` set a `sessionstate`, the last one the axis player's.

main()
{
	precacheModel("xmodel/barrel_black1");
	level.probe_pitch = 0;
	thread run();
	maps\mp\gametypes\tdm::main();
}

team_player(team)
{
	players = getentarray("player", "classname");
	for (i = 0; i < players.size; i++)
	{
		p = players[i];
		if (isdefined(p.sessionstate) && p.sessionstate == "playing" && isdefined(p.pers["team"]) && p.pers["team"] == team)
			return p;
	}
	return undefined;
}

hold(spot, yaw, viewer)
{
	self setOrigin(spot);
	for (;;)
	{
		pitch = 0;
		if (viewer)
			pitch = level.probe_pitch;
		self setPlayerAngles((pitch, yaw, 0));
		wait 0.05;
	}
}

phase(name)
{
	logPrint("PROBE phase " + gettime() + " " + name + "\n");
	wait 1;
}

run()
{
	viewer = undefined;
	target = undefined;
	while (!isdefined(viewer) || !isdefined(target))
	{
		wait 0.05;
		viewer = team_player("allies");
		target = team_player("axis");
	}
	wait 2;
	viewer thread hold((1000, 1216, -23), 0, 1);
	target thread hold((1256, 1216, -23), 180, 0);
	wait 1;
	phase("enemy");
	target.sessionteam = "allies";
	phase("mate");
	target.health = 40;
	phase("hurt");
	level.probe_pitch = -20;
	phase("over");
	level.probe_pitch = 0;
	barrel = spawn("script_model", (1128, 1216, 20));
	barrel setModel("xmodel/barrel_black1");
	phase("barrel");
	barrel delete();
	viewer.sessionteam = "none";
	target.sessionteam = "none";
	phase("none");
	viewer.sessionteam = "allies";
	phase("target_none");
	target.sessionteam = "axis";
	viewer.sessionstate = "dead";
	phase("dead");
	viewer.sessionstate = "spectator";
	viewer.sessionteam = "spectator";
	phase("spectator");
	viewer.sessionstate = "playing";
	viewer.sessionteam = "allies";
	target.sessionteam = "allies";
	target.sessionstate = "dead";
	phase("body");
	logPrint("PROBE done\n");
}
