// vcod's C4 shot probe for mp_crash (docs/research/cod4-collision.md
// 3.4.1.4), loaded over the map's own effects script under an fs_game as
// the owner pass probe is. The player named `shooter` (axis) throws a C4
// (cod4_probe --class specops_mp,0 --script sticky --weapon 38). Once it
// rests, the probe stands the player named `gunner` (allies) 60 units off
// the C4 and the shooter 100 past it on the same line, so the gunner's view
// at 93 under the shooter's origin crosses the C4 and ends in the floor
// short of him: with --script shoot --aim-z -93 his sighted rounds, with
// --script frag --aim-z -109 his frag. It logs the C4's `damage` notifies
// and its `death`, each of the gunner's `weapon_fired`, his grenade's
// origin each frame and a bulletTrace along the view.

main()
{
	level thread onConnect();
}

onConnect()
{
	for ( ;; )
	{
		level waittill( "connected", player );
		if ( player.name == "shooter" )
			player thread onThrower();
		else if ( player.name == "gunner" )
			level.gunner = player;
	}
}

onThrower()
{
	self endon( "disconnect" );
	self waittill( "spawned_player" );
	self waittill( "grenade_fire", c4, name );
	logPrint( "PROBE c4shot fire " + getTime() + " " + name + " " + c4 getEntityNumber() + "\n" );
	c4 thread watchC4();
	last = c4.origin;
	for ( i = 0; i < 40; i++ )
	{
		wait 0.05;
		if ( !isDefined( c4 ) )
			return;
		if ( c4.origin == last && i > 4 )
			break;
		last = c4.origin;
	}
	logPrint( "PROBE c4shot rest " + getTime() + " " + c4.origin[0] + " " + c4.origin[1] + " " + c4.origin[2] + " " + c4.angles[0] + " " + c4.angles[1] + " " + c4.angles[2] + "\n" );
	if ( !isDefined( level.gunner ) )
	{
		logPrint( "PROBE c4shot no_gunner\n" );
		return;
	}
	level.gunner thread watchGunner();
	dir = undefined;
	g = undefined;
	t = undefined;
	yaw = 0;
	for ( k = 0; k < 16; k++ )
	{
		yaw = k * 22.5;
		d = ( cos( yaw ), sin( yaw ), 0 );
		g = floorAt( c4.origin - d * 60, c4.origin[2] );
		t = floorAt( c4.origin + d * 100, c4.origin[2] );
		if ( !isDefined( g ) || !isDefined( t ) )
			continue;
		eye = g + ( 0, 0, 60 );
		aim = t + ( 0, 0, -93 );
		r = bulletTrace( eye, aim, 0, level.gunner );
		if ( isDefined( r["entity"] ) && r["entity"] == c4 )
		{
			dir = d;
			break;
		}
	}
	if ( !isDefined( dir ) )
	{
		logPrint( "PROBE c4shot no_line\n" );
		return;
	}
	self setOrigin( t );
	level.gunner setOrigin( g );
	logPrint( "PROBE c4shot placed " + getTime() + " yaw " + yaw + " gunner " + g[0] + " " + g[1] + " " + g[2] + " shooter " + t[0] + " " + t[1] + " " + t[2] + "\n" );
	for ( i = 0; i < 6; i++ )
	{
		wait 0.5;
		if ( !isDefined( c4 ) )
			return;
		eye = level.gunner.origin + ( 0, 0, 60 );
		aim = self.origin + ( 0, 0, -93 );
		r = bulletTrace( eye, aim, 0, level.gunner );
		logPrint( "PROBE c4shot line " + getTime() + " " + entName( r["entity"], c4, self ) + " " + r["fraction"] + " gunner " + level.gunner.origin[2] + " shooter " + self.origin[2] + "\n" );
	}
}

// The floor under `p` within 24 of `z`, or undefined.
floorAt( p, z )
{
	r = bulletTrace( ( p[0], p[1], z + 24 ), ( p[0], p[1], z - 24 ), 0, undefined );
	if ( r["fraction"] == 1 || isDefined( r["entity"] ) || r["normal"][2] < 0.9 )
		return undefined;
	if ( !bulletTracePassed( ( p[0], p[1], z + 24 ), ( p[0], p[1], z + 70 ), 0, undefined ) )
		return undefined;
	return r["position"];
}

watchC4()
{
	self thread watchDeath();
	self endon( "death" );
	for ( ;; )
	{
		self waittill( "damage", damage, attacker, dir, point, type, modelName, tagName, partName, iDFlags );
		who = "none";
		if ( isDefined( attacker ) && isPlayer( attacker ) )
			who = attacker.name;
		logPrint( "PROBE c4shot damage " + getTime() + " " + damage + " " + who + " " + type + " " + point[0] + " " + point[1] + " " + point[2] + " part " + partName + " flags " + iDFlags + "\n" );
	}
}

watchDeath()
{
	n = self getEntityNumber();
	self waittill( "death" );
	logPrint( "PROBE c4shot death " + getTime() + " " + n + "\n" );
	wait 1;
	logPrint( "PROBE c4shot done\n" );
}

watchGunner()
{
	self endon( "disconnect" );
	self thread watchFrag();
	for ( ;; )
	{
		self waittill( "weapon_fired" );
		logPrint( "PROBE c4shot fired " + getTime() + " " + self getCurrentWeapon() + "\n" );
	}
}

// The gunner's grenade (--script frag): its origin each frame until it goes.
watchFrag()
{
	self endon( "disconnect" );
	self waittill( "grenade_fire", g, name );
	logPrint( "PROBE c4shot frag " + getTime() + " " + name + " " + g getEntityNumber() + "\n" );
	for ( i = 0; i < 80; i++ )
	{
		if ( !isDefined( g ) )
			break;
		logPrint( "PROBE c4shot frag_at " + getTime() + " " + g.origin[0] + " " + g.origin[1] + " " + g.origin[2] + "\n" );
		wait 0.05;
	}
}

entName( e, c4, shooter )
{
	if ( !isDefined( e ) )
		return "none";
	if ( e == c4 )
		return "c4";
	if ( e == shooter )
		return "shooter";
	return "ent" + e getEntityNumber();
}
