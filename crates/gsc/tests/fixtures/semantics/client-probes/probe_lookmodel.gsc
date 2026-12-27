//	Whether a script_model between a player's eye and a trigger_lookat stops
//	isLookingAt and the "trigger" notify, on United Offensive's bas: a player
//	is stood on rings around every base's bomb, turned to it, and each spot
//	logs what a bulletTrace along his aim meets beside what isLookingAt says.
//	The first spot that looks gets a barrel put half way and taken away.
//	`+set probe_breach 1` breaches the bases first, `+set probe_base <n>`
//	stands him in one base alone.
//	Recipe and result: docs/research/cod11-gsc-object-model.md 23.1.

main()
{
	thread choreograph();
	maps\mp\gametypes\bas::main();
}

choreograph()
{
	precacheModel("xmodel/barrel_black1");
	wait 2;
	p = wait_player();
	wait 1;
	bases = getentarray("gmi_base", "targetname");
	if (getcvar("probe_breach") == "1")
	{
		for (i = 0; i < bases.size; i++)
		{
			bases[i].health = 0;
			bases[i] notify("damage", 1, p, (0, 0, 1), bases[i].origin, "MOD_GRENADE_SPLASH", p);
		}
		wait 1;
	}
	for (i = 0; i < bases.size; i++)
	{
		if (getcvar("probe_base") != "" && getcvarint("probe_base") != i)
			continue;
		b = bases[i];
		logPrint("PROBE base " + i + " " + b.script_team + " " + b.script_noteworthy + " " + b.origin + " health " + b.health + " model " + b.model + " bomb " + b.objectivemodel.model + " " + b.objectivemodel.origin + " trigger " + b.objective getEntityNumber() + "\n");
		b.objective thread watch_fires();
		p around(b, i);
	}
	logPrint("PROBE done\n");
}

around(b, n)
{
	at = b.objectivemodel.origin;
	barrel = false;
	for (r = 24; r <= 120; r += 32)
	{
		for (a = 0; a < 360; a += 30)
		{
			spot = at + (cos(a) * r, sin(a) * r, 0);
			down = bulletTrace(spot + (0, 0, 32), spot - (0, 0, 64), false, undefined);
			if (down["fraction"] == 1)
				continue;
			self setOrigin(down["position"] + (0, 0, 1));
			wait 0.6;
			if (!(self isOnGround()) || distance(self.origin, at) > 150)
				continue;
			for (up = 0; up <= 16; up += 16)
			{
				target = at + (0, 0, up);
				self setPlayerAngles(vectortoangles(target - (self.origin + (0, 0, 60))));
				wait 0.5;
				line = self look_line(b, target);
				logPrint("PROBE spot " + n + " " + r + " " + a + " " + up + " " + line + "\n");
				if (!barrel && self islookingat(b.objective) && distance(self.origin, at) > 70)
				{
					barrel = true;
					self with_barrel(b, target, n);
				}
			}
		}
	}
}

look_line(b, target)
{
	eye = self.origin + (0, 0, 60);
	hit = bulletTrace(eye, target, false, self);
	name = "none";
	if (hit["fraction"] < 1)
		name = "world";
	if (isdefined(hit["entity"]))
		name = hit["entity"].classname + ":" + hit["entity"].model;
	b.objective.fires = 0;
	wait 0.1;
	return "looking " + self islookingat(b.objective) + " fires " + b.objective.fires + " meets " + hit["fraction"] + " " + name + " from " + self.origin + " view " + self.angles;
}

with_barrel(b, target, n)
{
	eye = self.origin + (0, 0, 60);
	half = eye + maps\mp\_utility::vectorScale(target - eye, 0.5);
	barrel = spawn("script_model", half - (0, 0, 20));
	barrel setModel("xmodel/barrel_black1");
	wait 0.2;
	logPrint("PROBE barrel " + n + " shown " + self look_line(b, target) + "\n");
	barrel hide();
	wait 0.2;
	logPrint("PROBE barrel " + n + " hidden " + self look_line(b, target) + "\n");
	barrel delete();
	wait 0.2;
	logPrint("PROBE barrel " + n + " deleted " + self look_line(b, target) + "\n");
}

watch_fires()
{
	self.fires = 0;
	for (;;)
	{
		self waittill("trigger", other);
		self.fires++;
	}
}

wait_player()
{
	for (;;)
	{
		players = getentarray("player", "classname");
		for (i = 0; i < players.size; i++)
			if (players[i].sessionstate == "playing")
				return players[i];
		wait 0.05;
	}
}
