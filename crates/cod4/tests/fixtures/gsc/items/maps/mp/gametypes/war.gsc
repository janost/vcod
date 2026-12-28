// A CoD4 gametype for the spawned weapon capture (cod4-combat.md 6.1.1, run by
// tools/run_probe_cod4_gsc.sh): the one client stands still on mp_crash's floor
// at `level.spot`, but for a visit to the map's own `weapon_ak47_mp`. `weapon_*`
// entities hang and fall beside him, then one after the other spawns on him, and
// each take's stock is logged and set back to 0.
main()
{
	// The map's _art.gsc reads it.
	level.script = getDvar( "mapname" );
	level.callbackStartGameType = ::startGameType;
	level.callbackPlayerConnect = ::playerConnect;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::nothing;
	level.callbackPlayerKilled = ::nothing;
	level.callbackPlayerLastStand = ::nothing;
}

startGameType()
{
	precacheItem( "ak47_mp" );
	precacheItem( "m16_gl_mp" );
	precacheItem( "m4_mp" );
	precacheItem( "beretta_mp" );
	precacheItem( "frag_grenade_mp" );
	precacheItem( "flash_grenade_mp" );
	precacheItem( "smoke_grenade_mp" );
	precacheModel( "body_mp_usmc_assault" );
	level.spot = ( 1400, -2200, 88.125 );
	// Not precached: the spawn loads it.
	level.early = spawn( "weapon_mp5_mp", level.spot + ( -60, 200, 40 ), 1 );
	lies( "early", level.early );
	level.early thread later();
	logPrint( "PROBE ready_done\n" );
}

nothing( a, b, c, d, e, f, g, h, i )
{
}

later()
{
	wait 0.5;
	lies( "empty", self );
}

phase( name )
{
	logPrint( "PROBE phase " + name + " " + getTime() + "\n" );
}

lies( name, gun )
{
	logPrint( "PROBE " + name + " " + gun getEntityNumber() + " " + gun.classname + " " + gun.model + " " + gun.origin + " " + gun.angles + "\n" );
}

// One `weapon` on him: what he took, and whether it is gone.
take( weapon )
{
	self setWeaponAmmoClip( weapon, 0 );
	self setWeaponAmmoStock( weapon, 0 );
	wait 0.1;
	phase( "take" );
	gun = spawn( "weapon_" + weapon, self.origin + ( 0, 0, 20 ), 1 );
	wait 0.2;
	logPrint( "PROBE took " + weapon + " " + self getWeaponAmmoClip( weapon ) + " " + self getWeaponAmmoStock( weapon ) + " " + isDefined( gun ) + "\n" );
	if ( isDefined( gun ) )
		gun delete();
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
	self.sessionstate = "playing";
	self spawn( level.spot, ( 0, 90, 0 ) );
	self setModel( "body_mp_usmc_assault" );
	self giveWeapon( "ak47_mp" );
	self giveWeapon( "m16_gl_mp" );
	self giveWeapon( "beretta_mp" );
	self giveWeapon( "frag_grenade_mp" );
	self giveWeapon( "flash_grenade_mp" );
	self giveWeapon( "smoke_grenade_mp" );
	self setSpawnWeapon( "ak47_mp" );
	wait 1;
	lies( "early", level.early );

	// The map's own old school weapons, and what the load drew for its AK47.
	pickups = getEntArray( "oldschool_pickup", "targetname" );
	for ( i = 0; i < pickups.size; i++ )
	{
		lies( "map", pickups[i] );
		if ( pickups[i].classname != "weapon_ak47_mp" )
			continue;
		self setWeaponAmmoStock( "ak47_mp", 0 );
		self setOrigin( pickups[i].origin - ( 0, 0, 20 ) );
	}
	wait 0.3;
	logPrint( "PROBE map took " + self getWeaponAmmoStock( "ak47_mp" ) + "\n" );
	self setOrigin( level.spot );
	wait 0.3;

	phase( "lie" );
	hung = spawn( "weapon_AK47_mp", level.spot + ( 0, 200, 40 ), 1 );
	hung.angles = ( 0, 30, 0 );
	fell = spawn( "weapon_m16_gl_mp", level.spot + ( 60, 200, 40 ) );
	lies( "hung", hung );
	lies( "fell", fell );
	wait 1.5;
	lies( "hung", hung );
	lies( "fell", fell );
	hung delete();
	fell delete();
	wait 0.5;

	for ( i = 0; i < 4; i++ )
		self take( "ak47_mp" );
	for ( i = 0; i < 3; i++ )
		self take( "m16_gl_mp" );
	self take( "beretta_mp" );
	self take( "frag_grenade_mp" );
	self setOffhandSecondaryClass( "flash" );
	self take( "flash_grenade_mp" );
	self take( "smoke_grenade_mp" );
	self setOffhandSecondaryClass( "smoke" );
	self take( "flash_grenade_mp" );
	self take( "smoke_grenade_mp" );


	// The M4 is on the M16's ammo slot: he takes the stock and leaves the clip.
	self takeWeapon( "m16_gl_mp" );
	self giveWeapon( "m4_mp" );
	self setWeaponAmmoStock( "m4_mp", 0 );
	wait 0.1;
	for ( i = 0; i < 3; i++ )
	{
		phase( "share" );
		gun = spawn( "weapon_m16_gl_mp", self.origin + ( 0, 0, 20 ), 1 );
		wait 0.2;
		logPrint( "PROBE shared " + self getWeaponAmmoStock( "m4_mp" ) + "\n" );
		gun delete();
		wait 0.1;
	}
	phase( "done" );
}
