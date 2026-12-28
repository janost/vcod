// A jet's flame on the head of every living player, once a second.
main()
{
	level.player_fire = loadFx( "fire/jet_afterburner" );
	level thread flames();
}

flames()
{
	for ( ;; )
	{
		wait 1;
		players = getEntArray( "player", "classname" );
		for ( i = 0; i < players.size; i++ )
			if ( isAlive( players[i] ) )
				playFxOnTag( level.player_fire, players[i], "J_Head" );
	}
}
