// A CoD4 gametype for the mover capture (cod4-pmove.md 21, run by
// tools/run_probe_cod4_gsc.sh): the one client stands still on, beside and
// under mp_crash's brush model *11, 41 by 75 by 56 units, which the script moves over
// the floor at `level.spot`. Each phase logs `PROBE phase <name> <level time>`
// ahead of its verb. The Beretta he drops lies on the crate.
main()
{
	// The map's _art.gsc reads it.
	level.script = getDvar( "mapname" );
	level.callbackStartGameType = ::startGameType;
	level.callbackPlayerConnect = ::playerConnect;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::playerDamage;
	level.callbackPlayerKilled = ::nothing;
	level.callbackPlayerLastStand = ::nothing;
}

startGameType()
{
	precacheItem( "m16_mp" );
	precacheItem( "beretta_mp" );
	precacheItem( "c4_mp" );
	precacheModel( "body_mp_usmc_assault" );
	setDvar( "g_dropForwardSpeed", "0" );
	setDvar( "g_dropUpSpeedBase", "0" );
	setDvar( "g_dropUpSpeedRand", "0" );
	setDvar( "g_dropHorzSpeedRand", "0" );
	level.spot = ( 1400, -2200, 88.125 );
	// The stock scripts delete the map's old school weapons.
	pickups = getEntArray( "oldschool_pickup", "targetname" );
	for ( i = 0; i < pickups.size; i++ )
		pickups[i] delete();
	slabs = getEntArray( "script_brushmodel", "classname" );
	for ( i = 0; i < slabs.size; i++ )
	{
		logPrint( "PROBE brush " + slabs[i] getEntityNumber() + " " + slabs[i].origin + "\n" );
		if ( distance( slabs[i].origin, ( 1561, 598, 336 ) ) < 1 )
			level.slab = slabs[i];
	}
	logPrint( "PROBE ready_done\n" );
}

nothing( a, b, c, d, e, f, g, h, i )
{
}

playerDamage( eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc, psOffsetTime )
{
	logPrint( "PROBE damage " + getTime() + " " + iDamage + " " + sMeansOfDeath + "\n" );
}

phase( name )
{
	logPrint( "PROBE phase " + name + " " + getTime() + "\n" );
}

// The player to `at` off the floor spot, half a second before the next verb.
stand( name, at )
{
	self setOrigin( level.spot + at );
	phase( name );
	wait 0.5;
}

playerConnect()
{
	self waittill( "begin" );
	self.sessionteam = "none";
	self.spectatorclient = -1;
	self.archivetime = 0;
	self.psoffsettime = 0;
	self.statusicon = "";
	self.maxhealth = 100;
	self.health = 100;
	slab = level.slab;
	logPrint( "PROBE slab " + slab getEntityNumber() + " " + getTime() + "\n" );
	// Its top 60 off the floor.
	slab moveTo( level.spot + ( 0, 0, 32 ), 0.05 );
	wait 0.2;
	self.sessionstate = "playing";
	self spawn( level.spot + ( 0, 0, 61 ), ( 0, 0, 0 ) );
	self setModel( "body_mp_usmc_assault" );
	self giveWeapon( "m16_mp" );
	self giveWeapon( "beretta_mp" );
	self setSpawnWeapon( "m16_mp" );
	wait 1;
	gun = self dropItem( "beretta_mp" );
	self disableWeapons();
	if ( isDefined( gun ) )
		logPrint( "PROBE gun " + gun getEntityNumber() + "\n" );
	wait 1;

	self stand( "on", ( 10, 12, 60 ) );
	phase( "up" );
	slab moveZ( 24, 1 );
	wait 1.3;
	phase( "down" );
	slab moveZ( -24, 1 );
	wait 1.3;
	phase( "slide" );
	slab moveX( 24, 1 );
	wait 1.3;
	slab moveX( -24, 1 );
	wait 1.3;
	phase( "turn" );
	slab rotateYaw( 90, 1 );
	wait 1.3;
	slab rotateYaw( -90, 1 );
	wait 1.3;
	phase( "tilt" );
	slab rotatePitch( 4, 1 );
	wait 1.3;
	slab rotatePitch( -4, 1 );
	wait 1.3;

	self stand( "beside", ( 0, 66, 0 ) );
	phase( "push" );
	slab moveY( 48, 1 );
	wait 1.3;
	slab moveY( -48, 1 );
	wait 1.3;

	// By its corner, which his capsule meets later than his box.
	self stand( "corner", ( -56, 46, 0 ) );
	phase( "cut" );
	slab moveX( -60, 1 );
	wait 1.3;
	slab moveX( 60, 1 );
	wait 1.3;

	slab moveZ( 80, 0.5 );
	wait 0.7;
	self stand( "under", ( 0, 0, 0 ) );
	phase( "press" );
	slab moveZ( -80, 1 );
	wait 2;
	self stand( "freed", ( 0, 80, 0 ) );
	wait 1;

	self stand( "linked", ( 0, 66, 0 ) );
	self linkTo( slab );
	phase( "carry" );
	slab moveX( 24, 1 );
	wait 1.3;
	slab rotateYaw( 45, 1 );
	wait 1.3;
	self unlink();
	phase( "unlinked" );
	slab rotateYaw( -45, 1 );
	wait 1.3;
	slab moveX( -24, 1 );
	wait 1.3;

	// `delete()` of the parent lets him go.
	self stand( "tied", ( 0, 70, 0 ) );
	org = spawn( "script_origin", level.spot );
	self linkTo( org );
	phase( "held" );
	wait 0.5;
	phase( "orphan" );
	org delete();
	wait 0.5;

	phase( "done" );
}
