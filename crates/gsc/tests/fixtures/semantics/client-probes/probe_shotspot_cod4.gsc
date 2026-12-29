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
//	With `probe_weapon` the first client is a player who records himself
//	("shots/fp"): that gun, `probe_health`, his view turned to
//	`probe_allies_pitch` once. The comma list `probe_kit` gives him more:
//	frag_grenade_mp and smoke_grenade_mp on their keys, c4_mp on action slot 3,
//	`nightvision` on slot 1. The comma list `probe_fx` plays at `probe_fx_x`,
//	`_y`, `_z`, the first 6 s after his spawn, the rest 3 s apart, the last again
//	every 0.4 s for 8 s, as a car burns.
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
		precacheItem(allies_gun());
		kit = strTok(getDvar("probe_kit"), ",");
		for (i = 0; i < kit.size; i++)
		{
			if (kit[i] != "nightvision")
				precacheItem(kit[i]);
		}
		level.probe_teams[level.probe_teams.size] = "allies";
	}
	if (getDvar("probe_axis_x") != "")
	{
		mptype\mptype_axis_cqb::precache();
		precacheItem("ak47_mp");
		level.probe_teams[level.probe_teams.size] = "axis";
	}
	level.probe_next = 0;
	level.probe_fx = [];
	names = strTok(getDvar("probe_fx"), ",");
	for (i = 0; i < names.size; i++)
		level.probe_fx[i] = loadfx(names[i]);
	logPrint("PROBE start done\n");
}

allies_gun()
{
	if (getDvar("probe_weapon") != "")
		return getDvar("probe_weapon");
	return "m16_mp";
}

give_kit()
{
	kit = strTok(getDvar("probe_kit"), ",");
	for (i = 0; i < kit.size; i++)
	{
		if (kit[i] == "nightvision")
		{
			self setActionSlot(1, "nightvision");
			continue;
		}
		self giveWeapon(kit[i]);
		self giveMaxAmmo(kit[i]);
		if (kit[i] == "c4_mp")
			self setActionSlot(3, "weapon", "c4_mp");
		else if (kit[i] == "smoke_grenade_mp")
			self setOffhandSecondaryClass("smoke");
		else
			self switchToOffhand(kit[i]);
	}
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
		angles = (getDvarFloat("probe_" + team + "_pitch"), getDvarFloat("probe_" + team + "_yaw"), 0);
		self spawn(spot("probe_" + team + "_"), angles);
		weapon = allies_gun();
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
		if (team == "allies" && getDvar("probe_weapon") != "")
		{
			self give_kit();
			if (getDvarInt("probe_health") > 0)
				self.health = getDvarInt("probe_health");
			self setPlayerAngles(angles);
			logPrint("PROBE at " + self.origin + "\n");
			self thread scene();
			return;
		}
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

scene()
{
	wait 6;
	for (i = 0; i < level.probe_fx.size; i++)
	{
		logPrint("PROBE fx " + i + " " + getTime() + "\n");
		playFx(level.probe_fx[i], spot("probe_fx_"));
		wait 3;
	}
	for (i = 0; i < 20 && level.probe_fx.size > 0; i++)
	{
		playFx(level.probe_fx[level.probe_fx.size - 1], spot("probe_fx_"));
		wait 0.4;
	}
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
