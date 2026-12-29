// A CoD2 gametype for the bodies capture (tools/run_probe_cod2.sh bodies with
// PROBE_GSC pointing here), one client on mp_toujane at probe_x/y/z.
//
// First axis_flag, a turned trigger_radius, hangs 60 over his origin and then
// 45: `PROBE over <height> <heard> <isTouching>`, whether its thread heard him
// within the second. It stays at 45. Then the same of the map's trigger_hurt,
// 7745 about its origin and 8 high, turned on yaw alone, over 60 and 45 off,
// and turned on pitch too, over 60.
//
// Then a blow throws him at -x and the next one, a frame later, kills him in
// the air ahead of the brush model *10 (37 by 44 by 8): standing and crouched
// with its underside 56 off the floor, crouched and prone with it at 40. The killed callback leaves him `dead` and clones
// him as the stock one does. The three frames after it, the clone in the air, log
// `PROBE after <level time> <isTouching> <corpse's origin off the spot>`.
//
// Then single blows kill him standing on the floor, twelve such frames each: a
// bullet at -x with the way clear and with the model standing in it, a melee
// blow at +x, a grenade's at -y, a bullet with DFLAGS_NO_KNOCKBACK, a level one.
//
// Then the first of the air deaths and the first blow again, the killed callback
// a frame late with its clone, as stock tdm's `waittillframeend` can make it.
//
// Then *10, player clip alone, is put into him as the bullet kills him, no
// move, so nobody is pushed: 1 over the floor, 30 over it, and half a unit into
// his head with `setOrigin` holding him 60 up. Then that sinks him 5, 20, 40
// and 90 into the floor.
//
// Last a blow throws him and the same thread moves him: `setOrigin` 60 up, and
// `linkTo` with an `unlink` behind it.
main()
{
	level.callbackStartGameType = ::startGameType;
	level.callbackPlayerConnect = ::playerConnect;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::nothing;
	level.callbackPlayerKilled = ::playerKilled;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

startGameType()
{
	precacheItem("kar98k_mp");
	precacheModel("xmodel/playerbody_german_africa01");
	game["state"] = "playing";
}

nothing(a, b, c, d, e, f, g, h, i, j)
{
}

playerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc, timeOffset, deathAnimDuration)
{
	self.sessionstate = "dead";
	if(level.late)
		wait 0.05;
	self.corpse = self clonePlayer(deathAnimDuration);
	logPrint("PROBE killed " + getTime() + "\n");
}

life()
{
	self.sessionstate = "playing";
	self.health = 100;
	self spawn(level.spot, (0, getCvarFloat("probe_yaw"), 0));
	self giveWeapon("kar98k_mp");
	self setSpawnWeapon("kar98k_mp");
	// No model, no `player_die`.
	self setModel("xmodel/playerbody_german_africa01");
	logPrint("PROBE spawned " + getTime() + "\n");
}

playerConnect()
{
	self waittill("begin");
	self.sessionteam = "none";
	self.spectatorclient = -1;
	self.archivetime = 0;
	self.psoffsettime = 0;
	self.statusicon = "";
	self.maxhealth = 100;
	level.spot = (getCvarFloat("probe_x"), getCvarFloat("probe_y"), getCvarFloat("probe_z"));
	level.late = 0;
	level.over = getEnt("axis_flag", "targetname");
	level.hurt = getEntArray("trigger_hurt", "classname")[0];
	self life();
	level.over thread heard();
	level.hurt thread heard();
	self over(level.over, 60, level.spot);
	self over(level.over, 45, level.spot);
	at = (0, 0, level.spot[2] + 64);
	level.hurt.angles = (0, 5, 0);
	self over(level.hurt, 60, at);
	self over(level.hurt, 45, at);
	level.hurt.angles = (0.1, 5, 0);
	self over(level.hurt, 60, at);
	level.hurt.angles = (0, 0, 0);
	level.hurt.origin = (0, 0, 0);
	self dies(56, 1.5);
	self dies(56, 3);
	self dies(40, 2);
	self dies(40, 3);
	self blow("MOD_RIFLE_BULLET", 0, (-1, 0, 0.2), -200);
	self blow("MOD_RIFLE_BULLET", 0, (-1, 0, 0.2), -50);
	self blow("MOD_MELEE", 0, (1, 0, 0.2), -200);
	self blow("MOD_GRENADE_SPLASH", 1, (0, -1, 0.2), -200);
	self blow("MOD_RIFLE_BULLET", 4, (-1, 0, 0.2), -200);
	self blow("MOD_RIFLE_BULLET", 0, (-1, 0, 0), -200);
	level.late = 1;
	self dies(56, 1.5);
	self blow("MOD_RIFLE_BULLET", 0, (-1, 0, 0.2), -200);
	level.late = 0;
	self inside(1);
	self inside(30);
	self inside(129.6, -60);
	self inside(undefined, 5);
	self inside(undefined, 20);
	self inside(undefined, 40);
	self inside(undefined, 90);
	self moved(0);
	self moved(1);
	logPrint("PROBE done " + getTime() + "\n");
}

heard()
{
	self.heard = 0;
	for(;;)
	{
		self waittill("trigger", who);
		self.heard = 1;
	}
}

over(zone, up, at)
{
	zone.origin = at + (0, 0, up);
	zone.heard = 0;
	wait 1;
	logPrint("PROBE over " + up + " " + zone.heard + " " + self isTouching(zone) + "\n");
}

dies(under, after)
{
	slab(-60, under);
	wait after;
	self.health = 10000;
	self finishPlayerDamage(self, self, 5000, 0, "MOD_RIFLE_BULLET", "kar98k_mp", self.origin, (-1, 0, 0.3), "none", 0);
	wait 0.05;
	// 4: DFLAGS_NO_KNOCKBACK.
	self finishPlayerDamage(self, self, 20000, 4, "MOD_RIFLE_BULLET", "kar98k_mp", self.origin, (-1, 0, 0.3), "none", 0);
	self after(3);
	wait 0.85;
	self life();
}

blow(means, flags, dir, wall)
{
	slab(wall, 1);
	wait 1;
	self finishPlayerDamage(self, self, 5000, flags, means, "kar98k_mp", self.origin, dir, "none", 0);
	self after(12);
	wait 0.4;
	self life();
}

inside(under, sunk)
{
	wait 1;
	if(isDefined(under))
		getEntArray("script_brushmodel", "classname")[7].origin = level.spot - (2832, 1634, 123.125) + (0, 0, under);
	if(isDefined(sunk))
		self setOrigin(self.origin - (0, 0, sunk + 1));
	self finishPlayerDamage(self, self, 5000, 0, "MOD_RIFLE_BULLET", "kar98k_mp", self.origin, (-1, 0, 0.2), "none", 0);
	self after(12);
	// Away before he is back, or he holds it up.
	slab(-200, 1);
	wait 0.4;
	self life();
}

moved(linked)
{
	slab(-200, 1);
	wait 1;
	self.health = 10000;
	self finishPlayerDamage(self, self, 5000, 0, "MOD_RIFLE_BULLET", "kar98k_mp", self.origin, (-1, 0, 0.3), "none", 0);
	if(linked)
	{
		self linkTo(level.hurt);
		self unlink();
	}
	else
		self setOrigin(self.origin + (0, 0, 60));
	wait 1;
	self life();
}

slab(x, under)
{
	slab = getEntArray("script_brushmodel", "classname")[7];
	slab moveTo(level.spot - (2832, 1634, 131.125) + (x, 0, under + 8), 0.05);
}

after(frames)
{
	for(i = 0; i < frames; i++)
	{
		wait 0.05;
		logPrint("PROBE after " + getTime() + " " + self isTouching(level.over) + " " + (self.corpse.origin - level.spot) + "\n");
	}
}
