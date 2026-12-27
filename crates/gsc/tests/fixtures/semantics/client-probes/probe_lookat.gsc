//	The lookat trigger's fires and isLookingAt's answer, one logPrint each,
//	for the A/B in crates/server/tests/sd_plant_ab.rs. Run by
//	tools/run_probe.sh with the --probe-plant / --probe-defuse pair on the
//	server; the client halves write their own fixtures.

main()
{
	thread watch_lookats();
	thread watch_teleports();
	thread watch_bomb_defenders();
	thread watch_far();
	thread watch_barrel();
	maps\mp\gametypes\sd::main();
}

//	With `probe_far 1` every spectator is held, once per level, at a spot on
//	mp_carentan whose cluster neither sees nor is seen from the zone, the
//	charge or either teleport spot, so its snapshots show what of the plant
//	and the defuse reaches a client that cannot see them.
watch_far()
{
	if (getcvar("probe_far") != "1")
		return;
	if (getcvar("mapname") != "mp_carentan")
		return;
	level.probe_far = [];
	for (;;)
	{
		players = getentarray("player", "classname");
		for (i = 0; i < players.size; i++)
		{
			num = players[i] getEntityNumber();
			if (players[i].sessionstate == "spectator" && !isdefined(level.probe_far[num]))
			{
				players[i] spawn((2000, 1200, 0), (0, 90, 0));
				level.probe_far[num] = 1;
				logPrint("PROBE far " + num + " " + getTime() + " " + players[i].origin + "\n");
			}
		}
		wait 1;
	}
}

//	With `probe_barrel 1` the bomb trigger is set 128 units off the first
//	player in play, in the open, his view turned to it, and a barrel put half
//	way, hidden and taken away; each step logs what isLookingAt answers.
watch_barrel()
{
	if (getcvar("probe_barrel") != "1")
		return;
	precacheModel("xmodel/barrel_black1");
	p = undefined;
	while (!isdefined(p))
	{
		wait 0.5;
		players = getentarray("player", "classname");
		for (i = 0; i < players.size; i++)
			if (players[i].sessionstate == "playing")
				p = players[i];
	}
	wait 1;
	eye = p.origin + (0, 0, 60);
	for (yaw = 0; yaw < 360; yaw += 30)
	{
		dir = anglesToForward((0, yaw, 0));
		hit = bulletTrace(eye, eye + maps\mp\_utility::vectorScale(dir, 200), false, p);
		if (hit["fraction"] == 1)
			break;
	}
	trigger = getent("bombtrigger", "targetname");
	trigger.origin = eye + maps\mp\_utility::vectorScale(dir, 128) - (0, 0, 8);
	p setPlayerAngles((0, yaw, 0));
	wait 1;
	p barrel_line("none", trigger);
	barrel = spawn("script_model", eye + maps\mp\_utility::vectorScale(dir, 64) - (0, 0, 20));
	barrel setModel("xmodel/barrel_black1");
	p barrel_line("shown", trigger);
	barrel hide();
	p barrel_line("hidden", trigger);
	barrel delete();
	p barrel_line("deleted", trigger);
}

barrel_line(step, trigger)
{
	wait 0.5;
	logPrint("PROBE barrel " + step + " " + getTime() + " looking " + self islookingat(trigger) + "\n");
}

watch_lookats()
{
	wait 1;
	ents = getentarray("trigger_lookat", "classname");
	for (i = 0; i < ents.size; i++)
	{
		num = ents[i] getEntityNumber();
		logPrint("PROBE watch " + num + " trigger_lookat\n");
		ents[i] thread watch_one(num);
		ents[i] thread poll_lookingat(num);
	}
	logPrint("PROBE lookats " + ents.size + "\n");
}

//	One line per "trigger" notify: the trigger, the toucher, where it stood,
//	and the server clock, which is what pairs a fire with the probe's own
//	!trace line.
watch_one(num)
{
	self endon("death");
	for (;;)
	{
		self waittill("trigger", other);
		logPrint("PROBE fire " + num + " " + getTime() + " " + other getEntityNumber() + " " + other.origin + "\n");
	}
}

//	Once a server frame, every player isLookingAt answers true for.
poll_lookingat(num)
{
	self endon("death");
	for (;;)
	{
		players = getentarray("player", "classname");
		for (i = 0; i < players.size; i++)
		{
			if (players[i] islookingat(self))
				logPrint("PROBE looking " + num + " " + getTime() + " " + players[i] getEntityNumber() + "\n");
		}
		wait 0.05;
	}
}

//	The two probe clients spawn a town away from bombzone_A on mp_carentan --
//	the allied S&D spawns sit ~3500 units off, and a steered walk spends its
//	whole run in the streets -- so with `probe_teleport 1` each player is put
//	once per level on a teamdeathmatch spawn in the zone's own courtyard. The
//	A/B gate sets the cvar too and places its clients itself afterwards; an
//	unset cvar reads "", as sd.gsc relies on.
watch_teleports()
{
	if (getcvar("probe_teleport") != "1")
		return;
	if (getcvar("mapname") != "mp_carentan")
	{
		logPrint("PROBE teleport unsupported " + getcvar("mapname") + "\n");
		return;
	}
	//	`level` is new after a restart, so the flags clear with it and a
	//	restarted round teleports each player again once it has respawned.
	level.probe_tp = [];
	for (;;)
	{
		players = getentarray("player", "classname");
		for (i = 0; i < players.size; i++)
		{
			player = players[i];
			player try_teleport(player getEntityNumber());
		}
		wait 1;
	}
}

//	Early returns rather than a `continue`: one per reason this player is not
//	ready to be moved yet.
try_teleport(num)
{
	if (isdefined(level.probe_tp[num]))
		return;
	if (!isdefined(self.sessionstate))
		return;
	if (self.sessionstate != "playing")
		return;
	if (!isalive(self))
		return;
	if (!isdefined(self.pers["team"]))
		return;

	//	Both are mp_carentan mp_teamdeathmatch_spawn origins, 416 and 541
	//	units from bombzone_A.
	if (self.pers["team"] == game["attackers"])
		dest = (-512, 2688, -16);
	else
		dest = (216, 2088, -8);

	self setOrigin(dest);
	level.probe_tp[num] = 1;
	logPrint("PROBE teleport " + num + " " + self.pers["team"] + " " + dest + "\n");
}

//	The defuse half has to be at the charge before the 60 s fuse blows it, and
//	a walk across the courtyard does not get there: the flak88 and the cart
//	sit around the zone and a first run circled them for 90 s, reaching the
//	bomb 27 s after it had exploded. So once the plant has spawned the bomb
//	model, every alive defender is put 20 units from the charge toward where
//	the planter stood, at the planter's height. The planter itself goes
//	back to the attackers' spawn at the same moment: standing 88 units out
//	along the defender-to-bomb line it was what the lookat's body trace hit,
//	and no station fired until it left. Same cvar gate as the spawn teleport,
//	and once per level.
watch_bomb_defenders()
{
	if (getcvar("probe_teleport") != "1")
		return;
	if (getcvar("mapname") != "mp_carentan")
		return;

	for (;;)
	{
		if (isdefined(level.bombmodel))
			break;
		wait 0.05;
	}
	//	The defuse or the explosion can delete it between the poll and here.
	if (!isdefined(level.bombmodel))
		return;
	bomb = level.bombmodel.origin;

	planter = find_planter(bomb);
	if (!isdefined(planter))
	{
		logPrint("PROBE teleport_defender none\n");
		return;
	}
	//	20 units out from the charge along the planter's own approach line:
	//	inside the client's 28-unit stop and check_bomb's 32, so the defender
	//	never walks. A landing 24 units behind the planter (47 out) left the
	//	walk to close the gap past the flak88, whose script_model the client's
	//	box-sweep steer treats as solid where retail clips nothing, and it
	//	wandered the courtyard for the whole run.
	dir = vectornormalize(planter.origin - bomb);
	dest = (bomb[0] + dir[0] * 20, bomb[1] + dir[1] * 20, planter.origin[2]);

	players = getentarray("player", "classname");
	for (i = 0; i < players.size; i++)
	{
		player = players[i];
		player try_teleport_defender(player getEntityNumber(), dest);
	}

	//	After the defenders, since `dest` was taken off where the planter stood.
	//	The planter is still linked to the bombzone here (the success branch
	//	never unlinks; the zone's delete() is deferred), and G_RunClient
	//	re-anchors a linked player every frame, so a setOrigin alone was
	//	undone next frame. unlink() is a no-op on an unlinked entity.
	planter_dest = (-512, 2688, -16);
	planter unlink();
	planter setOrigin(planter_dest);
	logPrint("PROBE teleport_planter " + planter getEntityNumber() + " " + planter_dest + "\n");
}

//	The alive attacker nearest the bomb: whoever planted it.
find_planter(bomb)
{
	best = undefined;
	bestd = 0;
	players = getentarray("player", "classname");
	for (i = 0; i < players.size; i++)
	{
		player = players[i];
		if (isalive(player) && isdefined(player.pers["team"]) && player.pers["team"] == game["attackers"])
		{
			d = distance(player.origin, bomb);
			if (!isdefined(best) || d < bestd)
			{
				best = player;
				bestd = d;
			}
		}
	}
	return best;
}

try_teleport_defender(num, dest)
{
	if (!isalive(self))
		return;
	if (!isdefined(self.pers["team"]))
		return;
	if (self.pers["team"] == game["attackers"])
		return;

	self setOrigin(dest);
	logPrint("PROBE teleport_defender " + num + " " + dest + "\n");
}
