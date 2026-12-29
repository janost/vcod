// A CoD2 gametype for the mover capture (tools/run_probe_cod2.sh with
// PROBE_GSC pointing here): the one client stands still on, beside and under
// mp_toujane's brush model *10 (37 by 44 by 8 units, a flat top, two corners
// cut), which the script moves over the floor at probe_x/y/z. Each phase logs
// `PROBE phase <name> <level time>` before its verb. An mp40 lies on the slab.
main()
{
	level.callbackStartGameType = ::startGameType;
	level.callbackPlayerConnect = ::playerConnect;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::playerDamage;
	level.callbackPlayerKilled = ::nothing;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

startGameType()
{
	precacheItem("kar98k_mp");
	precacheItem("mp40_mp");
	game["state"] = "playing";
}

nothing(a, b, c, d, e, f, g, h, i)
{
}

playerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc, timeOffset)
{
	logPrint("PROBE damage " + getTime() + " " + iDamage + " " + sMeansOfDeath + "\n");
}

phase(name)
{
	logPrint("PROBE phase " + name + " " + getTime() + "\n");
}

// The player to `at` off the floor spot, half a second before the next verb.
stand(name, at)
{
	self setOrigin(level.spot + at);
	phase(name);
	wait 0.5;
}

playerConnect()
{
	self waittill("begin");
	self.sessionteam = "none";
	self.sessionstate = "playing";
	self.spectatorclient = -1;
	self.archivetime = 0;
	self.psoffsettime = 0;
	self.statusicon = "";
	self.maxhealth = 100;
	self.health = 100;
	level.spot = (getCvarFloat("probe_x"), getCvarFloat("probe_y"), getCvarFloat("probe_z"));
	slab = getEntArray("script_brushmodel", "classname")[7];
	logPrint("PROBE slab " + slab getEntityNumber() + " " + getTime() + "\n");
	// The model's middle over the spot, its top 60 off the floor.
	slab moveTo(level.spot - (2832, 1634, 131.125) + (0, 0, 60), 0.05);
	wait 0.2;
	self spawn(level.spot + (0, 0, 60), (0, getCvarFloat("probe_yaw"), 0));
	self giveWeapon("kar98k_mp");
	self setSpawnWeapon("kar98k_mp");
	gun = spawn("weapon_mp40_mp", level.spot + (0, 14, 70), 0);
	logPrint("PROBE gun " + gun getEntityNumber() + "\n");
	wait 1;

	// Up into the slab, which is moved away: he stops it where the move starts. Ahead of the turn,
	// whose rest of yaw leaves no move at zero.
	self stand("held", (0, 0, 0));
	phase("hold");
	slab moveTo(level.spot - (2832, 1634, 131.125) + (0, -60, 60), 0.05);
	wait 0.5;
	self stand("let", (0, 80, 0));
	slab moveTo(level.spot - (2832, 1634, 131.125) + (0, 0, 60), 0.05);
	wait 0.2;

	self stand("on", (0, 0, 60));
	phase("up");
	slab moveZ(24, 1);
	wait 1.3;
	phase("down");
	slab moveZ(-24, 1);
	wait 1.3;
	phase("slide");
	slab moveX(24, 1);
	wait 1.3;
	slab moveX(-24, 1);
	wait 1.3;
	phase("turn");
	slab rotateYaw(1, 1);
	wait 1.3;
	slab rotateYaw(-1, 1);
	wait 1.3;

	self stand("beside", (0, 60, 0));
	phase("push");
	slab moveY(48, 1);
	wait 1.3;
	slab moveY(-48, 1);
	wait 1.3;

	// By the cut corner, which his capsule meets later than his box.
	self stand("corner", (-70, 30, 0));
	phase("cut");
	slab moveX(-60, 1);
	wait 1.3;
	slab moveX(60, 1);
	wait 1.3;

	slab moveZ(40, 0.5);
	wait 0.7;
	self stand("under", (0, 0, 0));
	phase("press");
	slab moveZ(-60, 1);
	wait 2;
	self stand("freed", (0, 80, 0));
	wait 1;
	slab moveZ(20, 0.5);
	wait 0.7;

	self stand("linked", (0, 60, 0));
	self linkTo(slab);
	phase("carry");
	slab moveX(24, 1);
	wait 1.3;
	slab rotateYaw(1, 1);
	wait 1.3;
	self unlink();
	phase("unlinked");
	slab moveX(-24, 1);
	wait 1.3;

	// The slab written away from under the gun, alone and with a move that goes nowhere.
	low = slab.origin - (0, 0, 30);
	phase("written");
	slab.origin = low;
	wait 0.5;
	phase("dropped");
	slab moveTo(low, 0.05);
	wait 0.8;
	phase("done");
}
